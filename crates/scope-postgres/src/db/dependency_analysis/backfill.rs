use super::{
    DependencyAnalysisClaim, HEAD_LATERAL, database_u64, database_value, dependency_time,
    enqueue_dependency_analysis_target, graph_store::GRAPH_CODEC_VERSION, load_claim_from_job,
    validate_analyzer_version,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::{db::JobStore, error::PostgresError};
use scope_domain::repository::RepositoryIncarnation;
use sea_orm::{ConnectionTrait, DatabaseBackend, IsolationLevel, Statement, TransactionTrait};

pub(super) const VIEW_PROJECTION_RETRY_SECONDS: u64 = 60;

const FULL_VIEW_GRAPH_JOIN: &str = r#"
    LEFT JOIN LATERAL (
        SELECT incarnation_id, repo_version, head_oid, analyzer_version, updated_at_unix
        FROM scope_dependency_graphs
        WHERE repo_id = repository.id
          AND view_id = jsonb_path_query_first(
              repository.repo_config, '$.views[*] ? (@.zones == "all").id'
          ) #>> '{}'
          AND codec_version = $4
        ORDER BY updated_at_unix DESC
        LIMIT 1
    ) graph ON TRUE
"#;

const VIEW_PROJECTIONS_UNSETTLED: &str = r#"(
    EXISTS (
        SELECT 1
        FROM jsonb_array_elements(repository.repo_config -> 'views') configured_view
        LEFT JOIN scope_dependency_view_jobs view_job
            ON view_job.repo_id = repository.id
           AND view_job.view_id = configured_view ->> 'id'
        WHERE configured_view ->> 'zones' IS DISTINCT FROM 'all'
          AND (
              view_job.repo_id IS NULL
              OR ROW(
                  view_job.incarnation_id, view_job.repo_version, view_job.head_oid
              ) IS DISTINCT FROM ROW(
                  repository.incarnation_id, repository.content_version, head.head_oid
              )
              OR view_job.status IN ('pending', 'failed')
          )
    )
    AND NOT EXISTS (
        SELECT 1 FROM scope_dependency_view_jobs attempted
        WHERE attempted.repo_id = repository.id AND attempted.updated_at_unix > $3
    )
)"#;

const VIEW_PROJECTIONS_DUE: &str = r#"(
    EXISTS (
        SELECT 1
        FROM jsonb_array_elements(repository.repo_config -> 'views') configured_view
        LEFT JOIN scope_dependency_view_jobs view_job
            ON view_job.repo_id = repository.id
           AND view_job.view_id = configured_view ->> 'id'
        WHERE configured_view ->> 'zones' IS DISTINCT FROM 'all'
          AND (
              view_job.repo_id IS NULL
              OR ROW(
                  view_job.incarnation_id, view_job.repo_version, view_job.head_oid
              ) IS DISTINCT FROM ROW(
                  repository.incarnation_id, repository.content_version, head.head_oid
              )
              OR view_job.status IN ('pending', 'failed')
          )
    )
    AND graph.updated_at_unix <= $3
    AND NOT EXISTS (
        SELECT 1 FROM scope_dependency_view_jobs attempted
        WHERE attempted.repo_id = repository.id AND attempted.updated_at_unix > $3
    )
)"#;

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "enqueue_dependency_analysis_backfill"))]
    pub async fn enqueue_dependency_analysis_backfill(
        &self,
        analyzer_version: &str,
        now_unix: u64,
        limit: usize,
    ) -> Result<u64, PostgresError> {
        validate_analyzer_version(analyzer_version)?;
        if limit == 0 {
            return Ok(0);
        }
        let limit = i64::try_from(limit).map_err(|_| {
            PostgresError::internal_message("dependency backfill limit exceeds database bigint")
        })?;
        let projection_retry_cutoff =
            dependency_time(now_unix.saturating_sub(VIEW_PROJECTION_RETRY_SECONDS))?;
        let candidates = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    r#"
                    SELECT repository.id
                    FROM scope_repositories repository
                    JOIN {HEAD_LATERAL}
                    {FULL_VIEW_GRAPH_JOIN}
                    LEFT JOIN scope_dependency_analysis_jobs job ON job.repo_id = repository.id
                    WHERE (
                        graph.incarnation_id IS NULL OR ROW(
                            graph.incarnation_id, graph.repo_version,
                            graph.head_oid, graph.analyzer_version
                        ) IS DISTINCT FROM ROW(
                            repository.incarnation_id, repository.content_version,
                            head.head_oid, $1
                        ) OR {VIEW_PROJECTIONS_DUE}
                    ) AND (
                        job.repo_id IS NULL OR ROW(
                            job.incarnation_id, job.repo_version,
                            job.head_oid, job.analyzer_version
                        ) IS DISTINCT FROM ROW(
                            repository.incarnation_id, repository.content_version,
                            head.head_oid, $1
                        )
                    )
                    ORDER BY repository.id
                    LIMIT $2
                "#
                ),
                [
                    analyzer_version.into(),
                    limit.into(),
                    projection_retry_cutoff.into(),
                    GRAPH_CODEC_VERSION.into(),
                ],
            ))
            .await?;
        let mut enqueued = 0_u64;
        for candidate in candidates {
            let repo_id = database_value::<String>(&candidate, "id")?;
            let tx = self.db.begin().await?;
            lock_repository(&tx, &repo_id, RepositoryLock::MainWrite).await?;
            let current = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        r#"
                        SELECT repository.incarnation_id, repository.content_version,
                            head.head_oid,
                            COALESCE(ROW(
                                graph.incarnation_id, graph.repo_version,
                                graph.head_oid, graph.analyzer_version
                            ) IS NOT DISTINCT FROM ROW(
                                repository.incarnation_id, repository.content_version,
                                head.head_oid, $2
                            ), FALSE) AS graph_current,
                            COALESCE(ROW(
                                job.incarnation_id, job.repo_version,
                                job.head_oid, job.analyzer_version
                            ) IS NOT DISTINCT FROM ROW(
                                repository.incarnation_id, repository.content_version,
                                head.head_oid, $2
                            ), FALSE) AS job_current,
                            COALESCE({VIEW_PROJECTIONS_DUE}, FALSE) AS projections_due
                        FROM scope_repositories repository
                        JOIN {HEAD_LATERAL}
                        {FULL_VIEW_GRAPH_JOIN}
                        LEFT JOIN scope_dependency_analysis_jobs job ON job.repo_id = repository.id
                        WHERE repository.id = $1
                    "#
                    ),
                    [
                        repo_id.clone().into(),
                        analyzer_version.into(),
                        projection_retry_cutoff.into(),
                        GRAPH_CODEC_VERSION.into(),
                    ],
                ))
                .await?;
            let Some(current) = current else {
                tx.commit().await?;
                continue;
            };
            if database_value::<bool>(&current, "job_current")? {
                tx.commit().await?;
                continue;
            }
            if database_value::<bool>(&current, "graph_current")?
                && !database_value::<bool>(&current, "projections_due")?
            {
                tx.commit().await?;
                continue;
            }
            let incarnation = RepositoryIncarnation::new(
                &repo_id,
                database_value::<String>(&current, "incarnation_id")?,
            )
            .map_err(PostgresError::internal)?;
            let content_version =
                database_u64(&current, "content_version", "repository content version")?;
            let head_oid = database_value::<String>(&current, "head_oid")?;
            enqueue_dependency_analysis_target(
                &tx,
                &incarnation,
                content_version,
                &head_oid,
                analyzer_version,
                now_unix,
            )
            .await?;
            tx.commit().await?;
            enqueued += 1;
        }
        Ok(enqueued)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_terminal_view_projections"))]
    pub async fn claim_terminal_view_projections(
        &self,
        analyzer_version: &str,
        now_unix: u64,
        busy_repositories: &[String],
    ) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
        validate_analyzer_version(analyzer_version)?;
        let now = dependency_time(now_unix)?;
        let retry_cutoff = dependency_time(now_unix.saturating_sub(VIEW_PROJECTION_RETRY_SECONDS))?;
        let tx = self
            .db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await?;
        let Some(job) = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    r#"
                    UPDATE scope_dependency_analysis_jobs job
                    SET updated_at_unix = GREATEST(updated_at_unix, $1)
                    FROM (
                        SELECT candidate.repo_id
                        FROM scope_dependency_analysis_jobs candidate
                        JOIN scope_repositories repository ON repository.id = candidate.repo_id
                        JOIN {HEAD_LATERAL}
                        WHERE candidate.terminal_failure
                          AND candidate.repo_id <> ALL($4::text[])
                          AND candidate.analyzer_version = $2
                          AND ROW(
                              candidate.incarnation_id, candidate.repo_version, candidate.head_oid
                          ) IS NOT DISTINCT FROM ROW(
                              repository.incarnation_id, repository.content_version, head.head_oid
                          )
                          AND candidate.updated_at_unix <= $3
                          AND {VIEW_PROJECTIONS_UNSETTLED}
                        ORDER BY candidate.updated_at_unix, candidate.repo_id
                        FOR UPDATE OF candidate SKIP LOCKED
                        LIMIT 1
                    ) claimed
                    WHERE job.repo_id = claimed.repo_id
                    RETURNING job.*
                "#
                ),
                [
                    now.into(),
                    analyzer_version.into(),
                    retry_cutoff.into(),
                    busy_repositories.to_vec().into(),
                ],
            ))
            .await?
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let claim = load_claim_from_job(&tx, &job, String::new(), now_unix, false).await?;
        tx.commit().await?;
        Ok(claim)
    }
}
