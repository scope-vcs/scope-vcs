use crate::error::PostgresError;
use scope_domain::repo_config::REPO_CONFIG_VERSION;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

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
