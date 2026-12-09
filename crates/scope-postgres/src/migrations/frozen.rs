use crate::{
    db::{
        dependency_analysis::enqueue_dependency_analysis_for_repository,
        entities,
        projection_read_models::{
            eager_projection_read_models_missing, fold_live_projection_read_models,
            repository_views,
        },
        repository_rows::{repository_from_model, save_repository_rows},
    },
    error::PostgresError,
};
use scope_domain::repo_config::{REPO_CONFIG_VERSION, RepoConfig};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Statement,
};
use std::collections::BTreeMap;

pub(crate) async fn reconcile_drifted_visibility_labels<C>(
    conn: &C,
    now_unix: i64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    use entities::repository::{Column, Entity};
    let candidates = Entity::find()
        .select_only()
        .columns([Column::Id, Column::RepoConfig, Column::Policy])
        .filter(sea_orm::sea_query::Expr::cust(
            "jsonb_typeof(repo_config->'files'->'rules') = 'array' AND jsonb_array_length(repo_config->'files'->'rules') > 0",
        ))
        .order_by_asc(Column::Id)
        .into_tuple::<(String, serde_json::Value, serde_json::Value)>()
        .all(conn)
        .await?;
    let now_u64 = u64::try_from(now_unix)
        .map_err(|_| PostgresError::internal_message("migration timestamp cannot be negative"))?;
    for (repo_id, repo_config, policy) in candidates {
        let config: scope_domain::repo_config::RepoConfig =
            serde_json::from_value(repo_config).map_err(PostgresError::internal)?;
        config.validate().map_err(PostgresError::internal)?;
        if !live_file_labels_drifted(conn, &repo_id, &policy, &config).await? {
            continue;
        }
        let row = load_reconciliation_repository_model(conn, &repo_id).await?;
        let mut repo = repository_from_model(conn, row).await?;
        let before = repo.clone();
        let author_id = repo.record.owner_user_id.clone();
        let changed = scope_domain::reviewed_updates::config::apply_reviewed_config_to_repo(
            &mut repo,
            scope_domain::reviewed_updates::config::ReviewedConfigUpdateInput {
                occurred_at_unix: now_unix,
                author_id,
                config,
                open_requests_by_view: BTreeMap::new(),
            },
        )
        .map_err(scope_domain::repo_actions::reviewed_update_domain_error)?;
        if changed {
            save_repository_rows(conn, &before, &repo).await?;
            enqueue_dependency_analysis_for_repository(conn, &repo, now_u64).await?;
        }
    }
    Ok(())
}

async fn load_reconciliation_repository_model<C>(
    conn: &C,
    repo_id: &str,
) -> Result<entities::repository::Model, PostgresError>
where
    C: ConnectionTrait,
{
    let row = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id, incarnation_id, owner_handle, name, owner_user_id, description, \
                    website_url, publication_state, change_version, content_version, \
                    repo_config, policy \
             FROM scope_repositories WHERE id = $1",
            [repo_id.into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("drifted repository disappeared"))?;
    Ok(entities::repository::Model {
        id: row.try_get("", "id")?,
        incarnation_id: row.try_get("", "incarnation_id")?,
        owner_handle: row.try_get("", "owner_handle")?,
        name: row.try_get("", "name")?,
        owner_user_id: row.try_get("", "owner_user_id")?,
        description: row.try_get("", "description")?,
        website_url: row.try_get("", "website_url")?,
        publication_state: row.try_get("", "publication_state")?,
        vcs_backend: "git".to_string(),
        change_version: row.try_get("", "change_version")?,
        content_version: row.try_get("", "content_version")?,
        repo_config: row.try_get("", "repo_config")?,
        policy: row.try_get("", "policy")?,
    })
}

pub(crate) async fn fold_stale_projection_read_models<C>(conn: &C) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    if repository_configs_await_upgrade(conn).await? {
        return Ok(());
    }
    let repositories = entities::repository::Entity::find()
        .select_only()
        .column(entities::repository::Column::Id)
        .column(entities::repository::Column::ContentVersion)
        .filter(sea_orm::sea_query::Expr::cust(
            "EXISTS (SELECT 1 FROM scope_projection_read_models projection \
                WHERE projection.repo_id = scope_repositories.id \
                AND projection.repo_version < scope_repositories.content_version) \
             OR (NOT EXISTS (SELECT 1 FROM scope_projection_read_models projection \
                WHERE projection.repo_id = scope_repositories.id) \
                AND EXISTS (SELECT 1 FROM scope_logical_commits commit \
                WHERE commit.repo_id = scope_repositories.id))",
        ))
        .order_by_asc(entities::repository::Column::Id)
        .into_tuple::<(String, i64)>()
        .all(conn)
        .await?;
    for (repo_id, content_version) in repositories {
        let content_version = u64::try_from(content_version).map_err(|_| {
            PostgresError::internal_message("repository content version is negative")
        })?;
        let views = repository_views(conn, &repo_id).await?;
        if eager_projection_read_models_missing(conn, &repo_id, content_version, &views).await? {
            fold_live_projection_read_models(conn, &repo_id, content_version).await?;
        }
    }
    Ok(())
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

async fn live_file_labels_drifted<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    stored_policy_json: &serde_json::Value,
    config: &RepoConfig,
) -> Result<bool, PostgresError> {
    let stored_policy: scope_domain::policy::Policy =
        serde_json::from_value(stored_policy_json.clone()).map_err(PostgresError::internal)?;
    let rows = conn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT path, \"view\" FROM scope_live_files WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await?
        .into_iter()
        .map(|row| {
            Ok::<_, PostgresError>((
                row.try_get::<String>("", "path")?,
                row.try_get::<Option<String>>("", "view")?,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut paths = Vec::with_capacity(rows.len());
    let mut rules = Vec::new();
    for (path, zone) in rows {
        let parsed_path =
            scope_domain::policy::ScopePath::parse(path).map_err(PostgresError::internal)?;
        if let Some(zone) = zone {
            rules.push(scope_domain::policy::LabelRule {
                path: parsed_path.clone(),
                zone: scope_domain::views::ZoneId::parse(&zone).map_err(PostgresError::internal)?,
            });
        }
        paths.push(parsed_path);
    }
    let policy = stored_policy.join_rules(rules);
    Ok(
        !scope_domain::reviewed_updates::policy::policy_matches_config(
            &policy,
            config,
            paths.iter(),
        ),
    )
}
