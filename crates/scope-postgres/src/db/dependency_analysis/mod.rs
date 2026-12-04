use super::{
    GeneratedIdKind, JobStore, decode_json, generated_ids::generate_id,
    git_segments::load_main_pool_packs,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::{error::PostgresError, job_trace::QueuedTrace};
use scope_domain::{
    content::SourceBlob,
    dependency_analysis::{AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, StoredDependencyAnalysis},
    dependency_graph::{DependencyGraph, bounded_dependency_error},
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::{Repository, RepositoryIncarnation, git::GitHead, git::GitPoolPack},
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, IsolationLevel, QueryFilter,
    QueryOrder, QueryResult, Statement, TransactionTrait, TryGetable,
};

const MAX_DEPENDENCY_RETRY_SECONDS: i64 = 30 * 60;

mod backfill;
mod graph_store;
mod projections;
mod reads;
mod reuse;
#[cfg(test)]
mod tests;

use graph_store::DependencyGraphUpdate;
pub use projections::{
    ProjectedViewGraphState, ViewDependencyProjectionRecord, ViewProjectionWriteInput,
};
pub use reads::{DependencyGraphCacheKey, MaintainerDependencyGraphState};
pub use reuse::ViewProjectionIdentity;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencySnapshotFile {
    pub path: ScopePath,
    pub blob: SourceBlob,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyAnalysisClaim {
    pub incarnation: RepositoryIncarnation,
    pub content_version: u64,
    pub change_version: u64,
    pub git_head: GitHead,
    pub main_packs: Vec<GitPoolPack>,
    pub analyzer_version: String,
    pub lease_generation: String,
    pub files: Vec<DependencySnapshotFile>,
    pub reusable_analysis: Option<StoredDependencyAnalysis>,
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

pub(super) async fn live_snapshot_files<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Vec<DependencySnapshotFile>, PostgresError> {
    super::entities::live_file::Entity::find()
        .filter(super::entities::live_file::Column::RepoId.eq(repo_id))
        .order_by_asc(super::entities::live_file::Column::Path)
        .all(conn)
        .await?
        .into_iter()
        .map(|row| {
            Ok(DependencySnapshotFile {
                path: ScopePath::parse(row.path).map_err(PostgresError::internal)?,
                blob: decode_json(row.content)?,
            })
        })
        .collect()
}

pub(super) async fn load_claim_from_job<C: ConnectionTrait>(
    conn: &C,
    job: &QueryResult,
    lease_generation: String,
    now_unix: u64,
    load_reusable: bool,
) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
    let repo_id = database_value::<String>(job, "repo_id")?;
    let repository = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT incarnation_id, change_version, content_version FROM scope_repositories WHERE id = $1",
            [repo_id.clone().into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("dependency job has no repository"))?;
    let head = super::entities::git_head::Entity::find_by_id(repo_id.clone())
        .one(conn)
        .await?
        .ok_or_else(|| PostgresError::internal_message("dependency job has no Git head"))?
        .try_into_domain()?;
    let incarnation = RepositoryIncarnation::new(
        repo_id.clone(),
        database_value::<String>(&repository, "incarnation_id")?,
    )
    .map_err(PostgresError::internal)?;
    let content_version =
        database_u64(job, "repo_version", "dependency target repository version")?;
    let analyzer_version = database_value::<String>(job, "analyzer_version")?;
    if incarnation.incarnation_id() != database_value::<String>(job, "incarnation_id")?
        || content_version
            != database_u64(&repository, "content_version", "repository content version")?
        || head.head_oid != database_value::<String>(job, "head_oid")?
    {
        enqueue_dependency_analysis_target(
            conn,
            &incarnation,
            database_u64(&repository, "content_version", "repository content version")?,
            &head.head_oid,
            &analyzer_version,
            now_unix,
        )
        .await?;
        return Ok(None);
    }
    let files = live_snapshot_files(conn, &repo_id).await?;
    let reusable_analysis = if load_reusable {
        load_reusable_analysis(
            conn,
            &repo_id,
            incarnation.incarnation_id(),
            &head.head_oid,
            &analyzer_version,
        )
        .await?
    } else {
        None
    };
    Ok(Some(DependencyAnalysisClaim {
        incarnation,
        content_version,
        change_version: database_u64(&repository, "change_version", "repository change version")?,
        main_packs: load_main_pool_packs(conn, &repo_id).await?,
        git_head: head,
        analyzer_version,
        lease_generation,
        files,
        reusable_analysis,
        queued_trace: QueuedTrace::from_column(database_value(job, "traceparent")?),
    }))
}

pub(super) async fn enqueue_dependency_analysis_for_repository<C: ConnectionTrait>(
    conn: &C,
    repository: &Repository,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let Some(head) = &repository.git_head else {
        return Ok(());
    };
    enqueue_dependency_analysis_target(
        conn,
        &repository.incarnation(),
        repository.record.content_version,
        &head.head_oid,
        DEPENDENCY_ANALYZER_VERSION,
        now_unix,
    )
    .await
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_dependency_analysis"))]
    pub async fn claim_dependency_analysis(
        &self,
        worker_id: &str,
        analyzer_version: &str,
        now_unix: u64,
        lease_seconds: u64,
    ) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
        if worker_id.trim().is_empty() {
            return Err(PostgresError::internal_message(
                "dependency analysis worker identity is empty",
            ));
        }
        validate_analyzer_version(analyzer_version)?;
        let now = dependency_time(now_unix)?;
        let lease_expires = lease_expiry(now, lease_seconds)?;
        let lease_generation = generate_id(GeneratedIdKind::DependencyAnalysisLease)?;
        let tx = self
            .db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await?;
        let Some(job) = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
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
                ],
            ))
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
        let now = dependency_time(now_unix)?;
        let expires = lease_expiry(now, lease_seconds)?;
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE scope_dependency_analysis_jobs
                 SET lease_expires_at_unix = $3, updated_at_unix = GREATEST(updated_at_unix, $2)
                 WHERE repo_id = $1 AND lease_generation = $4 AND lease_expires_at_unix > $2",
                [
                    claim.incarnation.repository_id().into(),
                    now.into(),
                    expires.into(),
                    claim.lease_generation.clone().into(),
                ],
            ))
            .await?;
        Ok(result.rows_affected() == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_dependency_analysis_claim"))]
    pub async fn complete_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        output: AnalyzerOutput,
        graph: Option<DependencyGraph>,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        if output.analyzer_version != claim.analyzer_version {
            return Err(PostgresError::internal_message(
                "dependency analyzer output version does not match its claim",
            ));
        }
        let analysis = StoredDependencyAnalysis::from_output(&claim.git_head.head_oid, output)
            .map_err(PostgresError::internal)?;
        let graph = graph.unwrap_or_else(|| DependencyGraph::from_analysis(&analysis));
        self.persist_dependency_analysis_claim(
            claim,
            analysis,
            DependencyGraphUpdate::Replace(Box::new(graph)),
            now_unix,
        )
        .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_reused_dependency_analysis_claim"))]
    pub async fn complete_reused_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        let analysis = claim.reusable_analysis.clone().ok_or_else(|| {
            PostgresError::internal_message("dependency claim has no reusable analysis")
        })?;
        self.persist_dependency_analysis_claim(
            claim,
            analysis,
            DependencyGraphUpdate::KeepCurrentHead,
            now_unix,
        )
        .await
    }

    async fn persist_dependency_analysis_claim(
        &self,
        claim: &DependencyAnalysisClaim,
        analysis: StoredDependencyAnalysis,
        graph: DependencyGraphUpdate,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        if analysis.commit_oid != claim.git_head.head_oid
            || analysis.analyzer_version != claim.analyzer_version
        {
            return Err(PostgresError::internal_message(
                "dependency analysis identity does not match its claim",
            ));
        }
        let now = dependency_time(now_unix)?;
        let graph = graph_store::EncodedDependencyGraph::encode(&analysis, graph)?;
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
        let config: RepoConfig = decode_json(database_value::<serde_json::Value>(
            &repository,
            "repo_config",
        )?)?;
        let graph = graph_store::store_dependency_graph(&tx, claim, &config, graph, now).await?;
        let report = graph
            .dependency_report(&analysis.analyzer_version, &config)
            .map_err(PostgresError::internal)?;
        tx.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
                INSERT INTO scope_dependency_analyses (
                    repo_id, incarnation_id, head_oid, analyzer_version, analysis, completed_at_unix
                ) VALUES ($1, $2, $3, $4, $5, $6)
                ON CONFLICT (repo_id) DO UPDATE SET
                    incarnation_id = EXCLUDED.incarnation_id, head_oid = EXCLUDED.head_oid,
                    analyzer_version = EXCLUDED.analyzer_version, analysis = EXCLUDED.analysis,
                    completed_at_unix = EXCLUDED.completed_at_unix
            "#,
            [
                claim.incarnation.repository_id().into(),
                claim.incarnation.incarnation_id().into(),
                claim.git_head.head_oid.clone().into(),
                claim.analyzer_version.clone().into(),
                serde_json::to_value(&analysis)
                    .map_err(PostgresError::internal)?
                    .into(),
                now.into(),
            ],
        ))
        .await?;
        tx.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
                INSERT INTO scope_dependency_reports (
                    repo_id, incarnation_id, repo_version, head_oid,
                    analyzer_version, report, completed_at_unix
                ) VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT (repo_id) DO UPDATE SET
                    incarnation_id = EXCLUDED.incarnation_id, repo_version = EXCLUDED.repo_version,
                    head_oid = EXCLUDED.head_oid, analyzer_version = EXCLUDED.analyzer_version,
                    report = EXCLUDED.report, completed_at_unix = EXCLUDED.completed_at_unix
            "#,
            [
                claim.incarnation.repository_id().into(),
                claim.incarnation.incarnation_id().into(),
                dependency_version(claim.content_version)?.into(),
                claim.git_head.head_oid.clone().into(),
                claim.analyzer_version.clone().into(),
                serde_json::to_value(&report)
                    .map_err(PostgresError::internal)?
                    .into(),
                now.into(),
            ],
        ))
        .await?;
        let deleted = tx
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM scope_dependency_analysis_jobs
             WHERE repo_id = $1 AND lease_generation = $2",
                [
                    claim.incarnation.repository_id().into(),
                    claim.lease_generation.clone().into(),
                ],
            ))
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
        let now = dependency_time(now_unix)?;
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
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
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
            ))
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
    let version = dependency_version(repo_version)?;
    let now = dependency_time(now_unix)?;
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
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
        "#,
        [
            incarnation.repository_id().into(),
            incarnation.incarnation_id().into(),
            version.into(),
            head_oid.into(),
            analyzer_version.into(),
            now.into(),
            QueuedTrace::current().into_column().into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn current_claim_repository<C: ConnectionTrait>(
    conn: &C,
    claim: &DependencyAnalysisClaim,
    now: i64,
) -> Result<Option<QueryResult>, PostgresError> {
    conn.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
            SELECT repository.repo_config
            FROM scope_dependency_analysis_jobs job
            JOIN scope_repositories repository ON repository.id = job.repo_id
            JOIN scope_git_heads head ON head.repo_id = job.repo_id
            WHERE job.repo_id = $1 AND job.lease_generation = $2
              AND job.lease_expires_at_unix > $3
              AND job.incarnation_id = $4 AND job.repo_version = $5
              AND job.head_oid = $6 AND job.analyzer_version = $7
              AND repository.incarnation_id = job.incarnation_id
              AND repository.content_version = job.repo_version
              AND head.head_oid = job.head_oid
        "#,
        [
            claim.incarnation.repository_id().into(),
            claim.lease_generation.clone().into(),
            now.into(),
            claim.incarnation.incarnation_id().into(),
            dependency_version(claim.content_version)?.into(),
            claim.git_head.head_oid.clone().into(),
            claim.analyzer_version.clone().into(),
        ],
    ))
    .await
    .map_err(PostgresError::internal)
}

async fn load_reusable_analysis<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    incarnation_id: &str,
    head_oid: &str,
    analyzer_version: &str,
) -> Result<Option<StoredDependencyAnalysis>, PostgresError> {
    let row = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT analysis FROM scope_dependency_analyses
             WHERE repo_id = $1 AND incarnation_id = $2 AND head_oid = $3 AND analyzer_version = $4",
            [
                repo_id.into(),
                incarnation_id.into(),
                head_oid.into(),
                analyzer_version.into(),
            ],
        ))
        .await?;
    row.map(|row| decode_json(database_value::<serde_json::Value>(&row, "analysis")?))
        .transpose()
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

fn dependency_version(version: u64) -> Result<i64, PostgresError> {
    i64::try_from(version).map_err(|_| {
        PostgresError::internal_message("dependency repository version exceeds database bigint")
    })
}

fn dependency_time(now_unix: u64) -> Result<i64, PostgresError> {
    i64::try_from(now_unix).map_err(|_| {
        PostgresError::internal_message("dependency analysis time exceeds database bigint")
    })
}

fn database_u64(row: &QueryResult, column: &str, label: &str) -> Result<u64, PostgresError> {
    u64::try_from(database_value::<i64>(row, column)?)
        .map_err(|_| PostgresError::internal_message(format!("{label} is negative")))
}

fn database_value<T: TryGetable>(row: &QueryResult, column: &str) -> Result<T, PostgresError> {
    row.try_get::<T>("", column)
        .map_err(PostgresError::internal)
}
