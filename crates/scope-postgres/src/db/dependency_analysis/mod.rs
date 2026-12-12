use super::{GeneratedIdKind, JobStore, generated_ids::generate_id};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{error::PostgresError, job_trace::QueuedTrace};
use files::{HEAD_LATERAL, live_snapshot_files};
use scope_domain::{
    content::SourceBlob,
    dependency_graph::{DependencyGraph, bounded_dependency_error},
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    views::ZoneId,
};
use scope_vcs::ObjectId;
use sea_orm::{ConnectionTrait, IsolationLevel, QueryResult, TransactionTrait};

const MAX_DEPENDENCY_RETRY_SECONDS: i64 = 30 * 60;

mod backfill;
mod files;
mod graph_store;
mod projections;
mod reads;
mod reuse;
#[cfg(test)]
mod tests;

pub(in crate::db) use files::enqueue_current_dependency_analysis;
pub use files::native_snapshot_files;
pub use projections::{
    ProjectedViewGraphState, ViewDependencyProjectionRecord, ViewProjectionWriteInput,
};
pub use reads::{DependencyGraphCacheKey, MaintainerDependencyGraphState};
pub use reuse::ViewProjectionIdentity;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencySnapshotFile {
    pub path: ScopePath,
    pub blob: SourceBlob,
    pub native: Option<(ZoneId, ObjectId)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyAnalysisClaim {
    pub incarnation: RepositoryIncarnation,
    pub content_version: u64,
    pub change_version: u64,
    pub head_oid: String,
    pub analyzer_version: String,
    pub lease_generation: String,
    pub files: Vec<DependencySnapshotFile>,
    pub reusable_graph: bool,
    pub queued_trace: QueuedTrace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyFailureKind {
    Retryable,
    Terminal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DependencyCompletion {
    Completed,
    Stale,
}

pub(super) async fn load_claim_from_job<C: ConnectionTrait>(
    conn: &C,
    job: &QueryResult,
    lease_generation: String,
    now_unix: u64,
    load_reusable: bool,
) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
    let repo_id = job.col::<String>("repo_id")?;
    let current = reads::current_repository(conn, &repo_id)
        .await?
        .ok_or_else(|| PostgresError::internal_message("dependency job has no repository"))?;
    let Some(head_oid) = current.head_oid.clone() else {
        conn.pg_exec(
            "DELETE FROM scope_dependency_analysis_jobs WHERE repo_id = $1",
            [repo_id.into()],
        )
        .await?;
        return Ok(None);
    };
    let incarnation = RepositoryIncarnation::new(repo_id.clone(), current.incarnation_id.clone())
        .map_err(PostgresError::internal)?;
    let content_version = job.u64("repo_version", "dependency target repository version")?;
    let analyzer_version = job.col::<String>("analyzer_version")?;
    if incarnation.incarnation_id() != job.col::<String>("incarnation_id")?
        || content_version != current.content_version
        || head_oid != job.col::<String>("head_oid")?
    {
        enqueue_dependency_analysis_target(
            conn,
            &incarnation,
            current.content_version,
            &head_oid,
            &analyzer_version,
            now_unix,
        )
        .await?;
        return Ok(None);
    }
    let config = current.repo_config()?;
    let files = live_snapshot_files(conn, &repo_id).await?;
    let reusable_graph = if load_reusable {
        graph_store::has_reusable_graph(
            conn,
            &repo_id,
            &config,
            incarnation.incarnation_id(),
            &head_oid,
            &analyzer_version,
        )
        .await?
    } else {
        false
    };
    Ok(Some(DependencyAnalysisClaim {
        incarnation,
        content_version,
        change_version: current.change_version,
        head_oid,
        analyzer_version,
        lease_generation,
        files,
        reusable_graph,
        queued_trace: QueuedTrace::from_column(job.col("traceparent")?),
    }))
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn enqueue_dependency_analysis_for_repository<C: ConnectionTrait>(
    conn: &C,
    repository: &scope_domain::repository::Repository,
    now_unix: u64,
) -> Result<(), PostgresError> {
    enqueue_current_dependency_analysis(conn, &repository.record.id, now_unix).await
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_dependency_analysis"))]
    pub async fn claim_dependency_analysis(
        &self,
        worker_id: &str,
        analyzer_version: &str,
        now_unix: u64,
        lease_seconds: u64,
        busy_repositories: &[String],
    ) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
        if worker_id.trim().is_empty() {
            return Err(PostgresError::internal_message(
                "dependency analysis worker identity is empty",
            ));
        }
        validate_analyzer_version(analyzer_version)?;
        let now = now_unix.to_i64("dependency analysis time")?;
        let lease_expires = lease_expiry(now, lease_seconds)?;
        let lease_generation = generate_id(GeneratedIdKind::DependencyAnalysisLease)?;
        let tx = self
            .db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await?;
        let Some(job) = tx
            .pg_one(
                r#"
                    UPDATE scope_dependency_analysis_jobs job
                    SET lease_generation = $3, lease_owner = $4,
                        lease_expires_at_unix = $2, updated_at_unix = GREATEST(updated_at_unix, $1)
                    FROM (
                        SELECT repo_id FROM scope_dependency_analysis_jobs
                        WHERE next_run_at_unix <= $1
                          AND (lease_expires_at_unix IS NULL OR lease_expires_at_unix <= $1)
                          AND analyzer_version = $5
                          AND NOT terminal_failure
                          AND repo_id <> ALL($6::text[])
                        ORDER BY next_run_at_unix, updated_at_unix, repo_id
                        FOR UPDATE SKIP LOCKED LIMIT 1
                    ) claimed
                    WHERE job.repo_id = claimed.repo_id
                    RETURNING job.*
                "#,
                [
                    now.into(),
                    lease_expires.into(),
                    lease_generation.clone().into(),
                    worker_id.into(),
                    analyzer_version.into(),
                    busy_repositories.to_vec().into(),
                ],
            )
            .await?
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let claim = load_claim_from_job(&tx, &job, lease_generation, now_unix, true).await?;
        tx.commit().await?;
        Ok(claim)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "renew_dependency_analysis_claim"))]
    pub async fn renew_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        now_unix: u64,
        lease_seconds: u64,
    ) -> Result<bool, PostgresError> {
        let now = now_unix.to_i64("dependency analysis time")?;
        let expires = lease_expiry(now, lease_seconds)?;
        let result = self
            .db
            .pg_exec(
                "UPDATE scope_dependency_analysis_jobs
                 SET lease_expires_at_unix = $3, updated_at_unix = GREATEST(updated_at_unix, $2)
                 WHERE repo_id = $1 AND lease_generation = $4 AND lease_expires_at_unix > $2",
                [
                    claim.incarnation.repository_id().into(),
                    now.into(),
                    expires.into(),
                    claim.lease_generation.clone().into(),
                ],
            )
            .await?;
        Ok(result.rows_affected() == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_dependency_analysis_claim"))]
    pub async fn complete_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        graph: DependencyGraph,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        let now = now_unix.to_i64("dependency analysis time")?;
        let encoded = graph_store::EncodedDependencyGraph::encode(graph, &claim.head_oid)?;
        let tx = self.db.begin().await?;
        lock_repository(
            &tx,
            claim.incarnation.repository_id(),
            RepositoryLock::MainWrite,
        )
        .await?;
        let Some(repository) = current_claim_repository(&tx, claim, now).await? else {
            tx.commit().await?;
            return Ok(DependencyCompletion::Stale);
        };
        let config: RepoConfig = repository.json("repo_config")?;
        graph_store::store_dependency_graph(&tx, claim, &config, encoded, now).await?;
        let deleted = tx
            .pg_exec(
                "DELETE FROM scope_dependency_analysis_jobs
             WHERE repo_id = $1 AND lease_generation = $2",
                [
                    claim.incarnation.repository_id().into(),
                    claim.lease_generation.clone().into(),
                ],
            )
            .await?;
        if deleted.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(DependencyCompletion::Stale);
        }
        tx.commit().await?;
        Ok(DependencyCompletion::Completed)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_reused_dependency_analysis_claim"))]
    pub async fn complete_reused_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        if !claim.reusable_graph {
            return Err(PostgresError::internal_message(
                "dependency claim has no reusable graph",
            ));
        }
        let now = now_unix.to_i64("dependency analysis time")?;
        let tx = self.db.begin().await?;
        lock_repository(
            &tx,
            claim.incarnation.repository_id(),
            RepositoryLock::MainWrite,
        )
        .await?;
        let Some(repository) = current_claim_repository(&tx, claim, now).await? else {
            tx.commit().await?;
            return Ok(DependencyCompletion::Stale);
        };
        let config: RepoConfig = repository.json("repo_config")?;
        if !graph_store::refresh_reused_dependency_graph(&tx, claim, &config, now).await? {
            tx.rollback().await?;
            return Err(PostgresError::internal_message(
                "reusable dependency graph is no longer present",
            ));
        }
        let deleted = tx
            .pg_exec(
                "DELETE FROM scope_dependency_analysis_jobs
             WHERE repo_id = $1 AND lease_generation = $2",
                [
                    claim.incarnation.repository_id().into(),
                    claim.lease_generation.clone().into(),
                ],
            )
            .await?;
        if deleted.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(DependencyCompletion::Stale);
        }
        tx.commit().await?;
        Ok(DependencyCompletion::Completed)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "fail_dependency_analysis_claim"))]
    pub async fn fail_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        error: &str,
        failure_kind: DependencyFailureKind,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        let now = now_unix.to_i64("dependency analysis time")?;
        let error = bounded_dependency_error(error);
        let tx = self.db.begin().await?;
        lock_repository(
            &tx,
            claim.incarnation.repository_id(),
            RepositoryLock::MainWrite,
        )
        .await?;
        if current_claim_repository(&tx, claim, now).await?.is_none() {
            tx.commit().await?;
            return Ok(false);
        }
        let updated = tx
            .pg_exec(
                r#"
                UPDATE scope_dependency_analysis_jobs
                SET lease_generation = NULL, lease_owner = NULL, lease_expires_at_unix = NULL,
                    attempts = attempts + 1,
                    terminal_failure = $6,
                    next_run_at_unix = CASE WHEN $6 THEN $3
                        ELSE $3 + LEAST($5, 5 * (1::bigint << LEAST(attempts, 9))) END,
                    last_error = $4, updated_at_unix = GREATEST(updated_at_unix, $3)
                WHERE repo_id = $1 AND lease_generation = $2
            "#,
                [
                    claim.incarnation.repository_id().into(),
                    claim.lease_generation.clone().into(),
                    now.into(),
                    error.clone().into(),
                    MAX_DEPENDENCY_RETRY_SECONDS.into(),
                    (failure_kind == DependencyFailureKind::Terminal).into(),
                ],
            )
            .await?;
        if updated.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }
}

pub(super) async fn enqueue_dependency_analysis_target<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    repo_version: u64,
    head_oid: &str,
    analyzer_version: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    validate_analyzer_version(analyzer_version)?;
    let version = repo_version.to_i64("dependency repository version")?;
    let now = now_unix.to_i64("dependency analysis time")?;
    conn.pg_run(r#"
            INSERT INTO scope_dependency_analysis_jobs (
                repo_id, incarnation_id, repo_version, head_oid, analyzer_version,
                attempts, next_run_at_unix, lease_generation, lease_owner,
                lease_expires_at_unix, last_error, created_at_unix, updated_at_unix, traceparent
            ) VALUES ($1, $2, $3, $4, $5, 0, $6, NULL, NULL, NULL, NULL, $6, $6, $7)
            ON CONFLICT (repo_id) DO UPDATE SET
                incarnation_id = EXCLUDED.incarnation_id,
                repo_version = EXCLUDED.repo_version,
                head_oid = EXCLUDED.head_oid,
                analyzer_version = EXCLUDED.analyzer_version,
                attempts = 0,
                next_run_at_unix = EXCLUDED.next_run_at_unix,
                lease_generation = NULL,
                lease_owner = NULL,
                lease_expires_at_unix = NULL,
                last_error = NULL,
                terminal_failure = FALSE,
                updated_at_unix = GREATEST(scope_dependency_analysis_jobs.updated_at_unix, EXCLUDED.updated_at_unix),
                traceparent = COALESCE(EXCLUDED.traceparent, scope_dependency_analysis_jobs.traceparent)
            WHERE ROW(
                scope_dependency_analysis_jobs.incarnation_id,
                scope_dependency_analysis_jobs.repo_version,
                scope_dependency_analysis_jobs.head_oid,
                scope_dependency_analysis_jobs.analyzer_version
            ) IS DISTINCT FROM ROW(
                EXCLUDED.incarnation_id, EXCLUDED.repo_version,
                EXCLUDED.head_oid, EXCLUDED.analyzer_version
            )
        "#, [
            incarnation.repository_id().into(),
            incarnation.incarnation_id().into(),
            version.into(),
            head_oid.into(),
            analyzer_version.into(),
            now.into(),
            QueuedTrace::current().into_column().into(),
        ]).await
}

async fn current_claim_repository<C: ConnectionTrait>(
    conn: &C,
    claim: &DependencyAnalysisClaim,
    now: i64,
) -> Result<Option<QueryResult>, PostgresError> {
    conn.pg_one(
        format!(
            r#"
            SELECT repository.repo_config
            FROM scope_dependency_analysis_jobs job
            JOIN scope_repositories repository ON repository.id = job.repo_id
            JOIN {HEAD_LATERAL}
            WHERE job.repo_id = $1 AND job.lease_generation = $2
              AND job.lease_expires_at_unix > $3
              AND job.incarnation_id = $4 AND job.repo_version = $5
              AND job.head_oid = $6 AND job.analyzer_version = $7
              AND repository.incarnation_id = job.incarnation_id
              AND repository.content_version = job.repo_version
              AND head.head_oid = job.head_oid
        "#
        ),
        [
            claim.incarnation.repository_id().into(),
            claim.lease_generation.clone().into(),
            now.into(),
            claim.incarnation.incarnation_id().into(),
            claim
                .content_version
                .to_i64("dependency repository version")?
                .into(),
            claim.head_oid.clone().into(),
            claim.analyzer_version.clone().into(),
        ],
    )
    .await
}

fn validate_analyzer_version(version: &str) -> Result<(), PostgresError> {
    if version.trim().is_empty() || version.len() > 200 {
        return Err(PostgresError::internal_message(
            "dependency analyzer version must contain 1 to 200 bytes",
        ));
    }
    Ok(())
}

fn lease_expiry(now: i64, lease_seconds: u64) -> Result<i64, PostgresError> {
    if lease_seconds == 0 {
        return Err(PostgresError::internal_message(
            "dependency analysis lease must be greater than zero",
        ));
    }
    now.checked_add(i64::try_from(lease_seconds).map_err(|_| {
        PostgresError::internal_message("dependency analysis lease exceeds database bigint")
    })?)
    .ok_or_else(|| {
        PostgresError::internal_message("dependency analysis lease expiry exceeds database bigint")
    })
}
