use crate::{
    db::{
        generated_ids::{GeneratedIdKind, generate_id},
        integer_columns::u64_to_i64,
    },
    error::PostgresError,
    job_trace::QueuedTrace,
};
use scope_domain::{content::SourceBlob, repo_config::REPO_CONFIG_VERSION};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

const SOURCE_BLOB_DELETE_GRACE_SECONDS: u64 = 600;

const LEGACY_HISTORY_RETIRED: &str = "this Scope release no longer ships the legacy Git history engine; migrate the database with an older release that still does before deploying this one";

pub(crate) async fn reconcile_drifted_visibility_labels<C>(
    conn: &C,
    _now_unix: i64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    refuse_legacy_history(
        conn,
        "m0123_reconcile_visibility_labels",
        "SELECT repo.id FROM scope_repositories repo \
         WHERE jsonb_typeof(repo.repo_config->'files'->'rules') = 'array' \
           AND jsonb_array_length(repo.repo_config->'files'->'rules') > 0 \
           AND EXISTS (SELECT 1 FROM scope_live_files live WHERE live.repo_id = repo.id) \
         ORDER BY repo.id LIMIT 1",
    )
    .await
}

pub(crate) async fn fold_stale_projection_read_models<C>(conn: &C) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    if repository_configs_await_upgrade(conn).await? {
        return Ok(());
    }
    refuse_legacy_history(
        conn,
        "projection read model fold",
        "SELECT repo.id FROM scope_repositories repo \
         WHERE EXISTS (SELECT 1 FROM scope_projection_read_models projection \
                WHERE projection.repo_id = repo.id \
                AND projection.repo_version < repo.content_version) \
            OR (NOT EXISTS (SELECT 1 FROM scope_projection_read_models projection \
                WHERE projection.repo_id = repo.id) \
                AND EXISTS (SELECT 1 FROM scope_logical_commits commit \
                WHERE commit.repo_id = repo.id)) \
         ORDER BY repo.id LIMIT 1",
    )
    .await
}

async fn refuse_legacy_history<C>(conn: &C, step: &str, sql: &str) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let pending = conn
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .map(|row| row.try_get::<String>("", "id"))
        .transpose()?;
    match pending {
        None => Ok(()),
        Some(repo_id) => Err(PostgresError::conflict(format!(
            "{step}: repository {repo_id} still needs legacy Git history processing; {LEGACY_HISTORY_RETIRED}"
        ))),
    }
}

async fn repository_configs_await_upgrade<C>(conn: &C) -> Result<bool, PostgresError>
where
    C: ConnectionTrait,
{
    conn.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!(
            "SELECT EXISTS (SELECT 1 FROM scope_repositories \
                WHERE COALESCE((repo_config->>'version')::int, 0) < {REPO_CONFIG_VERSION}) AS awaiting"
        ),
    ))
    .await?
    .ok_or_else(|| PostgresError::internal_message("Postgres did not return a row"))?
    .try_get::<bool>("", "awaiting")
    .map_err(PostgresError::internal)
}

pub(crate) async fn queue_pending_source_blob_deletion_rows<C>(
    conn: &C,
    blobs: impl IntoIterator<Item = SourceBlob>,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let first_attempt = now_unix
        .checked_add(SOURCE_BLOB_DELETE_GRACE_SECONDS)
        .ok_or_else(|| {
            PostgresError::internal_message("source blob cleanup time exceeds u64 range")
        })?;
    let first_attempt = u64_to_i64(first_attempt, "source blob cleanup first attempt")?;
    let now = u64_to_i64(now_unix, "cleanup creation time")?;
    for blob in blobs {
        let object_key =
            serde_json::to_string(&blob.content_ref).map_err(PostgresError::internal)?;
        conn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO scope_orphan_object_jobs (object_key, generation, sha256, git_oid, \
                size_bytes, attempts, next_run_at_unix, last_error, completed_at_unix, \
                created_at_unix, updated_at_unix, traceparent) \
             VALUES ($1, $2, $3, $4, $5, 0, $6, NULL, NULL, $7, $7, $8) \
             ON CONFLICT (object_key) DO UPDATE SET generation = EXCLUDED.generation, \
                sha256 = EXCLUDED.sha256, git_oid = EXCLUDED.git_oid, \
                size_bytes = EXCLUDED.size_bytes, attempts = EXCLUDED.attempts, \
                next_run_at_unix = EXCLUDED.next_run_at_unix, last_error = EXCLUDED.last_error, \
                completed_at_unix = EXCLUDED.completed_at_unix, \
                updated_at_unix = EXCLUDED.updated_at_unix, \
                traceparent = COALESCE(EXCLUDED.traceparent, scope_orphan_object_jobs.traceparent)",
            [
                object_key.into(),
                generate_id(GeneratedIdKind::CleanupGeneration)?.into(),
                blob.sha256.into(),
                blob.git_oid.into(),
                u64_to_i64(blob.size_bytes, "source blob size")?.into(),
                first_attempt.into(),
                now.into(),
                QueuedTrace::current().into_column().into(),
            ],
        ))
        .await?;
    }
    Ok(())
}
