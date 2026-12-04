use super::{
    DependencyAnalysisClaim, database_u64, database_value, decode_json, dependency_time,
    dependency_version, enqueue_dependency_analysis_target, load_claim_from_job,
    validate_analyzer_version,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::{db::JobStore, error::PostgresError};
use scope_domain::{
    dependency_analysis::ExtractorVersions, repo_config::RepoConfig,
    repository::RepositoryIncarnation,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, IsolationLevel, Statement, TransactionTrait};

pub(super) const VIEW_PROJECTION_RETRY_SECONDS: u64 = 60;

const VIEW_PROJECTIONS_UNSETTLED: &str = r#"(
    EXISTS (
        SELECT 1
        FROM jsonb_array_elements(repository.repo_config -> 'views') configured_view
        LEFT JOIN scope_dependency_view_jobs view_job
            ON view_job.repo_id = repository.id
           AND view_job.view_id = configured_view ->> 'id'
        WHERE configured_view ->> 'includes' IS DISTINCT FROM 'all'
          AND (
              view_job.repo_id IS NULL
              OR ROW(
                  view_job.incarnation_id, view_job.repo_version,
                  view_job.head_oid, view_job.extractor_versions_key
              ) IS DISTINCT FROM ROW(
                  repository.incarnation_id, repository.content_version, head.head_oid, $3
              )
              OR view_job.status IN ('pending', 'failed')
          )
    )
    AND NOT EXISTS (
        SELECT 1 FROM scope_dependency_view_jobs attempted
        WHERE attempted.repo_id = repository.id AND attempted.updated_at_unix > $4
    )
)"#;

const VIEW_PROJECTIONS_DUE: &str = r#"(
    EXISTS (
        SELECT 1
        FROM jsonb_array_elements(repository.repo_config -> 'views') configured_view
        LEFT JOIN scope_dependency_view_jobs view_job
            ON view_job.repo_id = repository.id
           AND view_job.view_id = configured_view ->> 'id'
        WHERE configured_view ->> 'includes' IS DISTINCT FROM 'all'
          AND (
              view_job.repo_id IS NULL
              OR ROW(
                  view_job.incarnation_id, view_job.repo_version,
                  view_job.head_oid, view_job.extractor_versions_key
              ) IS DISTINCT FROM ROW(
                  repository.incarnation_id, repository.content_version, head.head_oid, $3
              )
              OR view_job.status IN ('pending', 'failed')
          )
    )
    AND report.completed_at_unix <= $4
    AND NOT EXISTS (
        SELECT 1 FROM scope_dependency_view_jobs attempted
        WHERE attempted.repo_id = repository.id AND attempted.updated_at_unix > $4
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
        let extractor_versions_key = ExtractorVersions::js_ts_default().canonical_key();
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
                    JOIN scope_git_heads head ON head.repo_id = repository.id
                    LEFT JOIN scope_dependency_reports report ON report.repo_id = repository.id
                    LEFT JOIN scope_dependency_analysis_jobs job ON job.repo_id = repository.id
                    WHERE (
                        report.repo_id IS NULL OR ROW(
                            report.incarnation_id, report.repo_version,
                            report.head_oid, report.analyzer_version
                        ) IS DISTINCT FROM ROW(
                            repository.incarnation_id, repository.content_version,
                            head.head_oid, $1
                        ) OR NOT EXISTS (
                            SELECT 1 FROM scope_dependency_graphs graph
                            WHERE graph.repo_id = repository.id
                              AND graph.view_id = jsonb_path_query_first(
                                  repository.repo_config, '$.views[*] ? (@.includes == "all").id'
                              ) #>> '{{}}'
                              AND graph.extractor_versions_key = $3
                              AND graph.incarnation_id = repository.incarnation_id
                              AND graph.repo_version = repository.content_version
                              AND graph.head_oid = head.head_oid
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
                    extractor_versions_key.clone().into(),
                    projection_retry_cutoff.into(),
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
                            repository.repo_config, head.head_oid,
                            COALESCE(ROW(
                                report.incarnation_id, report.repo_version,
                                report.head_oid, report.analyzer_version
                            ) IS NOT DISTINCT FROM ROW(
                                repository.incarnation_id, repository.content_version,
                                head.head_oid, $2
                            ), FALSE) AS report_current,
                            COALESCE(ROW(
                                job.incarnation_id, job.repo_version,
                                job.head_oid, job.analyzer_version
                            ) IS NOT DISTINCT FROM ROW(
                                repository.incarnation_id, repository.content_version,
                                head.head_oid, $2
                            ), FALSE) AS job_current,
                            COALESCE({VIEW_PROJECTIONS_DUE}, FALSE) AS projections_due
                        FROM scope_repositories repository
                        JOIN scope_git_heads head ON head.repo_id = repository.id
                        LEFT JOIN scope_dependency_reports report ON report.repo_id = repository.id
                        LEFT JOIN scope_dependency_analysis_jobs job ON job.repo_id = repository.id
                        WHERE repository.id = $1
                    "#
                    ),
                    [
                        repo_id.clone().into(),
                        analyzer_version.into(),
                        extractor_versions_key.clone().into(),
                        projection_retry_cutoff.into(),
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
            let incarnation = RepositoryIncarnation::new(
                &repo_id,
                database_value::<String>(&current, "incarnation_id")?,
            )
            .map_err(PostgresError::internal)?;
            let content_version =
                database_u64(&current, "content_version", "repository content version")?;
            let head_oid = database_value::<String>(&current, "head_oid")?;
            if database_value::<bool>(&current, "report_current")?
                && !database_value::<bool>(&current, "projections_due")?
                && current_graph_exists(
                    &tx,
                    &incarnation,
                    &decode_json::<RepoConfig>(database_value(&current, "repo_config")?)?,
                    content_version,
                    &head_oid,
                    &extractor_versions_key,
                )
                .await?
            {
                tx.commit().await?;
                continue;
            }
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
    ) -> Result<Option<DependencyAnalysisClaim>, PostgresError> {
        validate_analyzer_version(analyzer_version)?;
        let now = dependency_time(now_unix)?;
        let extractor_versions_key = ExtractorVersions::js_ts_default().canonical_key();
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
                        JOIN scope_git_heads head ON head.repo_id = repository.id
                        WHERE candidate.terminal_failure
                          AND candidate.analyzer_version = $2
                          AND ROW(
                              candidate.incarnation_id, candidate.repo_version, candidate.head_oid
                          ) IS NOT DISTINCT FROM ROW(
                              repository.incarnation_id, repository.content_version, head.head_oid
                          )
                          AND candidate.updated_at_unix <= $4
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
                    extractor_versions_key.into(),
                    retry_cutoff.into(),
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

async fn current_graph_exists<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    config: &RepoConfig,
    content_version: u64,
    head_oid: &str,
    extractor_versions_key: &str,
) -> Result<bool, PostgresError> {
    Ok(conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 AS present FROM scope_dependency_graphs
             WHERE repo_id = $1 AND view_id = $2 AND extractor_versions_key = $3
               AND incarnation_id = $4 AND repo_version = $5 AND head_oid = $6",
            [
                incarnation.repository_id().into(),
                config.views().full().as_str().into(),
                extractor_versions_key.into(),
                incarnation.incarnation_id().into(),
                dependency_version(content_version)?.into(),
                head_oid.into(),
            ],
        ))
        .await?
        .is_some())
}
