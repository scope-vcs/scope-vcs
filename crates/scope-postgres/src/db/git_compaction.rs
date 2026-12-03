use super::{
    GeneratedIdKind, JobStore, entities,
    generated_ids::generate_id,
    git_segments::{
        insert_git_pool_pack, load_main_pool_packs, load_request_pool_packs,
        request_chains_due_for_compaction, retire_git_segment,
    },
};
use crate::db::locks::{RepositoryLock, acquire_aggregate_lock, lock_repository};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait, FromQueryResult, Statement,
    TransactionTrait,
};
use {
    crate::{
        db::integer_columns::{i32_to_u32, i64_to_u64, u64_to_i64},
        error::PostgresError,
        job_trace::QueuedTrace,
    },
    scope_domain::repository::{
        RepositoryIncarnation,
        git::{GitPoolPack, GitPoolPackOwner},
        git_compaction::{GitCompactionChain, GitCompactionPlan},
    },
    std::collections::BTreeSet,
};

#[derive(Clone, Debug)]
pub struct GitCompactionCandidate {
    pub incarnation: RepositoryIncarnation,
    pub owner: String,
    pub name: String,
    pub plan: GitCompactionPlan,
}

#[derive(Clone, Debug)]
pub struct GitCompactionClaim {
    pub generation: u64,
    pub attempts: u32,
    pub queue_delay_ms: u64,
    pub candidate: Option<GitCompactionCandidate>,
    pub queued_trace: QueuedTrace,
    repo_id: String,
    lease_generation: String,
    refused: BTreeSet<GitCompactionChain>,
}

impl GitCompactionClaim {
    pub fn lease_generation(&self) -> &str {
        &self.lease_generation
    }
}

const MAX_COMPACTION_RETRY_SECONDS: i64 = 3_600;

pub(super) async fn commit_scheduling_git_compaction(
    tx: DatabaseTransaction,
    repo_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    schedule_git_compaction(&tx, repo_id, now_unix).await?;
    tx.commit().await?;
    Ok(())
}

async fn schedule_git_compaction<C>(
    conn: &C,
    repo_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let now = u64_to_i64(now_unix, "Git compaction schedule time")?;
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
            INSERT INTO scope_git_compaction_jobs (
                repo_id, generation, attempts, next_run_at_unix,
                lease_generation, lease_owner, lease_expires_at_unix,
                last_error, created_at_unix, updated_at_unix, traceparent
            ) VALUES ($1, 1, 0, $2, NULL, NULL, NULL, NULL, $2, $2, $3)
            ON CONFLICT (repo_id) DO UPDATE
            SET generation = scope_git_compaction_jobs.generation + 1,
                updated_at_unix = GREATEST(
                    scope_git_compaction_jobs.updated_at_unix,
                    EXCLUDED.updated_at_unix
                ),
                traceparent = COALESCE(
                    EXCLUDED.traceparent,
                    scope_git_compaction_jobs.traceparent
                )
        "#,
        [
            repo_id.into(),
            now.into(),
            QueuedTrace::current().into_column().into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn select_compaction<C>(
    conn: &C,
    repo_id: &str,
    max_source_bytes: u64,
    refused: &BTreeSet<GitCompactionChain>,
) -> Result<Option<GitCompactionPlan>, PostgresError>
where
    C: ConnectionTrait,
{
    let domain = |error: scope_domain::repository::git_compaction::GitCompactionError| {
        PostgresError::internal_message(error.to_string())
    };
    if !refused.contains(&GitCompactionChain::Main) {
        let main = load_main_pool_packs(conn, repo_id).await?;
        if let Some(plan) =
            GitCompactionPlan::select_main(&main, max_source_bytes).map_err(domain)?
        {
            return Ok(Some(plan));
        }
    }
    for (request_id, scope) in request_chains_due_for_compaction(conn, repo_id).await? {
        if refused.contains(&GitCompactionChain::Request {
            request_id: request_id.clone(),
            scope: scope.clone(),
        }) {
            continue;
        }
        let chain = load_request_pool_packs(conn, repo_id, &request_id, &scope).await?;
        if let Some(plan) =
            GitCompactionPlan::select_request(&chain, max_source_bytes).map_err(domain)?
        {
            return Ok(Some(plan));
        }
    }
    Ok(None)
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_git_compaction"))]
    pub async fn claim_git_compaction(
        &self,
        worker_id: &str,
        max_source_bytes: u64,
        now_unix: u64,
        lease_seconds: u64,
    ) -> Result<Option<GitCompactionClaim>, PostgresError> {
        if worker_id.trim().is_empty() {
            return Err(PostgresError::internal_message(
                "Git compaction worker identity is empty",
            ));
        }
        if lease_seconds == 0 {
            return Err(PostgresError::internal_message(
                "Git compaction lease must be greater than zero",
            ));
        }
        let now = u64_to_i64(now_unix, "Git compaction claim time")?;
        let lease_seconds = u64_to_i64(lease_seconds, "Git compaction lease")?;
        let lease_expires = now.checked_add(lease_seconds).ok_or_else(|| {
            PostgresError::internal_message("Git compaction lease expiry exceeds database bigint")
        })?;
        let lease_generation = generate_id(GeneratedIdKind::CleanupGeneration)?;
        let tx = self.db.begin().await?;
        let Some(job) =
            entities::git_compaction_job::Model::find_by_statement(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    UPDATE scope_git_compaction_jobs AS job
                    SET lease_generation = $4,
                        lease_owner = $3,
                        lease_expires_at_unix = $2,
                        updated_at_unix = $1
                    FROM (
                        SELECT repo_id
                        FROM scope_git_compaction_jobs
                        WHERE next_run_at_unix <= $1
                            AND (
                                lease_expires_at_unix IS NULL OR
                                lease_expires_at_unix <= $1
                            )
                        ORDER BY next_run_at_unix, updated_at_unix, repo_id
                        FOR UPDATE SKIP LOCKED
                        LIMIT 1
                    ) AS claimed
                    WHERE job.repo_id = claimed.repo_id
                    RETURNING job.*
                "#,
                [
                    now.into(),
                    lease_expires.into(),
                    worker_id.into(),
                    lease_generation.clone().into(),
                ],
            ))
            .one(&tx)
            .await?
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let repo = entities::repository::Entity::find_by_id(job.repo_id.clone())
            .one(&tx)
            .await?
            .ok_or_else(|| {
                PostgresError::internal_message("Git compaction job has no repository")
            })?;
        let incarnation = RepositoryIncarnation::new(job.repo_id.clone(), repo.incarnation_id)
            .map_err(|error| PostgresError::internal_message(error.to_string()))?;
        let refused = BTreeSet::new();
        let candidate = select_compaction(&tx, &job.repo_id, max_source_bytes, &refused)
            .await?
            .map(|plan| GitCompactionCandidate {
                incarnation,
                owner: repo.owner_handle,
                name: repo.name,
                plan,
            });
        let generation = i64_to_u64(job.generation, "Git compaction generation")?;
        let attempts = i32_to_u32(job.attempts, "Git compaction attempt count")?;
        let due_at_unix = i64_to_u64(job.next_run_at_unix, "Git compaction due time")?;
        tx.commit().await?;
        Ok(Some(GitCompactionClaim {
            generation,
            attempts,
            queue_delay_ms: now_unix.saturating_sub(due_at_unix).saturating_mul(1_000),
            candidate,
            queued_trace: QueuedTrace::from_column(job.traceparent),
            repo_id: job.repo_id,
            lease_generation,
            refused,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "refuse_git_compaction_candidate"))]
    pub async fn refuse_git_compaction_candidate(
        &self,
        claim: &mut GitCompactionClaim,
        max_source_bytes: u64,
    ) -> Result<(), PostgresError> {
        if let Some(candidate) = &claim.candidate {
            claim.refused.insert(candidate.plan.chain());
        }
        self.reselect_git_compaction_candidate(claim, max_source_bytes)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "reselect_git_compaction_candidate"))]
    pub async fn reselect_git_compaction_candidate(
        &self,
        claim: &mut GitCompactionClaim,
        max_source_bytes: u64,
    ) -> Result<(), PostgresError> {
        let Some(previous) = claim.candidate.take() else {
            return Ok(());
        };
        claim.candidate = select_compaction(
            self.db.as_ref(),
            &claim.repo_id,
            max_source_bytes,
            &claim.refused,
        )
        .await?
        .map(|plan| GitCompactionCandidate { plan, ..previous });
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_git_compaction_claim"))]
    pub async fn complete_git_compaction_claim(
        &self,
        claim: &GitCompactionClaim,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let now = u64_to_i64(now_unix, "Git compaction time")?;
        let tx = self.db.begin().await?;
        tx.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
                UPDATE scope_git_compaction_jobs
                SET lease_generation = NULL,
                    lease_owner = NULL,
                    lease_expires_at_unix = NULL,
                    next_run_at_unix = $3,
                    attempts = 0,
                    last_error = NULL,
                    updated_at_unix = GREATEST(updated_at_unix, $3)
                WHERE repo_id = $1
                    AND lease_generation = $2
                    AND generation > $4
            "#,
            [
                claim.repo_id.clone().into(),
                claim.lease_generation.clone().into(),
                now.into(),
                u64_to_i64(claim.generation, "Git compaction generation")?.into(),
            ],
        ))
        .await?;
        tx.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM scope_git_compaction_jobs
             WHERE repo_id = $1 AND lease_generation = $2 AND generation <= $3",
            [
                claim.repo_id.clone().into(),
                claim.lease_generation.clone().into(),
                u64_to_i64(claim.generation, "Git compaction generation")?.into(),
            ],
        ))
        .await?;
        tx.commit().await.map_err(PostgresError::internal)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "renew_git_compaction_claim"))]
    pub async fn renew_git_compaction_claim(
        &self,
        claim: &GitCompactionClaim,
        now_unix: u64,
        lease_seconds: u64,
    ) -> Result<bool, PostgresError> {
        if lease_seconds == 0 {
            return Err(PostgresError::internal_message(
                "Git compaction lease must be greater than zero",
            ));
        }
        let now = u64_to_i64(now_unix, "Git compaction time")?;
        let lease_seconds = u64_to_i64(lease_seconds, "Git compaction lease")?;
        let lease_expires = now.checked_add(lease_seconds).ok_or_else(|| {
            PostgresError::internal_message("Git compaction lease expiry exceeds database bigint")
        })?;
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    UPDATE scope_git_compaction_jobs
                    SET lease_expires_at_unix = $3,
                        updated_at_unix = GREATEST(updated_at_unix, $2)
                    WHERE repo_id = $1
                        AND lease_generation = $4
                        AND lease_expires_at_unix > $2
                "#,
                [
                    claim.repo_id.clone().into(),
                    now.into(),
                    lease_expires.into(),
                    claim.lease_generation.clone().into(),
                ],
            ))
            .await?;
        Ok(result.rows_affected() == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "continue_git_compaction_claim"))]
    pub async fn continue_git_compaction_claim(
        &self,
        claim: &GitCompactionClaim,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let now = u64_to_i64(now_unix, "Git compaction time")?;
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    UPDATE scope_git_compaction_jobs
                    SET lease_generation = NULL,
                        lease_owner = NULL,
                        lease_expires_at_unix = NULL,
                        next_run_at_unix = $3,
                        attempts = 0,
                        last_error = NULL,
                        updated_at_unix = GREATEST(updated_at_unix, $3)
                    WHERE repo_id = $1 AND lease_generation = $2
                "#,
                [
                    claim.repo_id.clone().into(),
                    claim.lease_generation.clone().into(),
                    now.into(),
                ],
            ))
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "fail_git_compaction_claim"))]
    pub async fn fail_git_compaction_claim(
        &self,
        claim: &GitCompactionClaim,
        error: &str,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let now = u64_to_i64(now_unix, "Git compaction time")?;
        let error = bounded_compaction_error(error);
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    UPDATE scope_git_compaction_jobs
                    SET lease_generation = NULL,
                        lease_owner = NULL,
                        lease_expires_at_unix = NULL,
                        attempts = attempts + 1,
                        next_run_at_unix = $3 + LEAST(
                            $5,
                            5 * (1::bigint << LEAST(attempts, 9))
                        ),
                        last_error = $4,
                        updated_at_unix = GREATEST(updated_at_unix, $3)
                    WHERE repo_id = $1 AND lease_generation = $2
                "#,
                [
                    claim.repo_id.clone().into(),
                    claim.lease_generation.clone().into(),
                    now.into(),
                    error.into(),
                    MAX_COMPACTION_RETRY_SECONDS.into(),
                ],
            ))
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "replace_pool_packs_with_compaction"))]
    pub async fn replace_pool_packs_with_compaction(
        &self,
        repo_id: &str,
        plan: &GitCompactionPlan,
        replacement: GitPoolPack,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        plan.validate_replacement(&replacement)
            .map_err(|error| PostgresError::internal_message(error.to_string()))?;
        let replacement_segment = replacement.storage.segment().ok_or_else(|| {
            PostgresError::internal_message("Git compaction replacement must be a segment")
        })?;
        let selected = plan.selected_packs();
        let tx = self.db.begin().await?;
        let current = match plan.owner() {
            GitPoolPackOwner::Main { .. } => {
                lock_repository(&tx, repo_id, RepositoryLock::MainWrite).await?;
                load_main_pool_packs(&tx, repo_id).await?
            }
            GitPoolPackOwner::Request {
                request_id, scope, ..
            } => {
                lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
                acquire_aggregate_lock(&tx, "request", request_id).await?;
                load_request_pool_packs(&tx, repo_id, request_id, scope).await?
            }
        };
        if !current
            .windows(selected.len())
            .any(|window| window == selected)
        {
            retire_git_segment(&tx, &replacement_segment.segment_id, now_unix).await?;
            tx.commit().await?;
            return Ok(false);
        }

        let selected_ids = selected
            .iter()
            .map(|pack| pack.id.clone())
            .collect::<Vec<_>>();
        let deleted = tx
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM scope_git_pool_packs
                 WHERE repo_id = $1 AND id = ANY($2)
                 RETURNING request_position",
                [repo_id.into(), selected_ids.into()],
            ))
            .await?;
        if deleted.len() != selected.len() {
            return Err(PostgresError::internal_message(
                "Git compaction removed an unexpected number of packs",
            ));
        }
        let request_position = deleted
            .iter()
            .map(|row| {
                row.try_get::<Option<i64>>("", "request_position")
                    .map_err(PostgresError::internal)
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .min()
            .map(|position| i64_to_u64(position, "Git request pack position"))
            .transpose()?;
        insert_git_pool_pack(&tx, repo_id, &replacement, request_position, now_unix).await?;
        for segment in selected.iter().filter_map(|pack| pack.storage.segment()) {
            if segment.segment_id != replacement_segment.segment_id {
                retire_git_segment(&tx, &segment.segment_id, now_unix).await?;
            }
        }
        tx.commit().await?;
        Ok(true)
    }
}

fn bounded_compaction_error(error: &str) -> String {
    let mut bounded = error.trim().chars().take(2_000).collect::<String>();
    if bounded.is_empty() {
        bounded = "Git compaction failed without a diagnostic".to_string();
    }
    bounded
}

#[cfg(test)]
mod tests;
