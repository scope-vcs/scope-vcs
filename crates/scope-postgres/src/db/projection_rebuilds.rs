use super::{
    JobStore, acquire_aggregate_lock, entities,
    integer_columns::{i64_to_u64, u64_to_i64},
    projection_read_models::fold_live_projection_read_models,
};
use crate::{error::PostgresError, job_trace::QueuedTrace};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, FromQueryResult, Statement,
    TransactionTrait,
};
use tracing::Instrument as _;

#[cfg(test)]
mod tests;

const MAX_ATTEMPTS: i64 = 12;
const MAX_RETRY_DELAY_SECS: i64 = 300;
const MAX_ERROR_CHARS: usize = 2_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectionRebuildSummary {
    pub claimed: usize,
    pub completed: usize,
    pub failed: usize,
}

#[derive(FromQueryResult)]
struct QueuedRebuild {
    repo_id: String,
    content_version: i64,
    attempts: i64,
    traceparent: Option<String>,
}

pub(super) async fn queue_projection_read_model_rebuild<C>(
    conn: &C,
    repo_id: &str,
    content_version: u64,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO scope_projection_rebuilds
             (repo_id, content_version, attempts, next_attempt_at_unix, last_error, traceparent)
         VALUES ($1, $2, 0, $3, NULL, $4)
         ON CONFLICT (repo_id) DO UPDATE SET
             content_version = EXCLUDED.content_version,
             attempts = 0,
             next_attempt_at_unix = EXCLUDED.next_attempt_at_unix,
             last_error = NULL,
             traceparent = EXCLUDED.traceparent",
        [
            repo_id.into(),
            u64_to_i64(content_version, "repository content version")?.into(),
            u64_to_i64(now_unix, "projection rebuild time")?.into(),
            QueuedTrace::current().into_column().into(),
        ],
    ))
    .await?;
    Ok(())
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "rebuild_queued_projection_read_models"))]
    pub async fn rebuild_queued_projection_read_models(
        &self,
        limit: usize,
        current_time: &(dyn Fn() -> Result<u64, PostgresError> + Send + Sync),
    ) -> Result<ProjectionRebuildSummary, PostgresError> {
        let now = || u64_to_i64(current_time()?, "projection rebuild time");
        let db = self.db.as_ref();
        let mut summary = ProjectionRebuildSummary::default();
        for _ in 0..limit {
            let Some(queued) = next_due(db, now()?).await? else {
                break;
            };
            summary.claimed += 1;
            let attempt = queued.attempts.saturating_add(1);
            let span = tracing::info_span!(
                parent: None,
                "job.projection_rebuild",
                otel.kind = "consumer",
                scope.job.kind = "projection_read_model_rebuild",
                scope.job.id = %queued.repo_id,
                scope.job.attempt = attempt,
            );
            QueuedTrace::from_column(queued.traceparent.clone()).link(&span);
            match rebuild(db, &queued).instrument(span.clone()).await {
                Ok(()) => summary.completed += 1,
                Err(error) => {
                    span.in_scope(|| {
                        tracing::warn!(
                            repo_id = %queued.repo_id,
                            attempt,
                            max_attempts = MAX_ATTEMPTS,
                            error = %error.message,
                            "projection rebuild failed"
                        );
                    });
                    postpone(db, &queued, attempt, &error.message, now()?).await?;
                    summary.failed += 1;
                }
            }
        }
        Ok(summary)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn queued_projection_rebuilds_for_tests(&self) -> Result<u64, PostgresError> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT count(*) AS queued FROM scope_projection_rebuilds",
            ))
            .await?
            .ok_or_else(|| {
                PostgresError::internal_message("projection rebuild count is missing")
            })?;
        i64_to_u64(row.try_get("", "queued")?, "queued projection rebuilds")
    }
}

async fn next_due(
    db: &DatabaseConnection,
    now: i64,
) -> Result<Option<QueuedRebuild>, PostgresError> {
    Ok(
        QueuedRebuild::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT repo_id, content_version, attempts, traceparent
             FROM scope_projection_rebuilds
             WHERE next_attempt_at_unix <= $1 AND attempts < $2
             ORDER BY next_attempt_at_unix, repo_id
             LIMIT 1",
            [now.into(), MAX_ATTEMPTS.into()],
        ))
        .one(db)
        .await?,
    )
}

async fn rebuild(db: &DatabaseConnection, queued: &QueuedRebuild) -> Result<(), PostgresError> {
    let tx = db.begin().await?;
    acquire_aggregate_lock(&tx, "repository", &queued.repo_id).await?;
    let still_queued = tx
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM scope_projection_rebuilds
             WHERE repo_id = $1 AND content_version = $2 AND attempts = $3",
            [
                queued.repo_id.as_str().into(),
                queued.content_version.into(),
                queued.attempts.into(),
            ],
        ))
        .await?
        .rows_affected()
        == 1;
    if still_queued
        && let Some(repo) = entities::repository::Entity::find_by_id(queued.repo_id.clone())
            .one(&tx)
            .await?
        && repo.content_version == queued.content_version
    {
        let content_version = i64_to_u64(repo.content_version, "repository content version")?;
        fold_live_projection_read_models(&tx, &repo.id, content_version).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn postpone(
    db: &DatabaseConnection,
    queued: &QueuedRebuild,
    attempt: i64,
    error: &str,
    now: i64,
) -> Result<(), PostgresError> {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE scope_projection_rebuilds
         SET attempts = $3, next_attempt_at_unix = $4, last_error = $5
         WHERE repo_id = $1 AND content_version = $2 AND attempts = $6",
        [
            queued.repo_id.as_str().into(),
            queued.content_version.into(),
            attempt.into(),
            now.saturating_add(retry_delay_seconds(attempt)).into(),
            error
                .chars()
                .take(MAX_ERROR_CHARS)
                .collect::<String>()
                .into(),
            queued.attempts.into(),
        ],
    ))
    .await?;
    Ok(())
}

fn retry_delay_seconds(attempt: i64) -> i64 {
    let exponent = u32::try_from(attempt.saturating_sub(1).clamp(0, 6)).unwrap_or_default();
    5_i64
        .saturating_mul(2_i64.pow(exponent))
        .min(MAX_RETRY_DELAY_SECS)
}
