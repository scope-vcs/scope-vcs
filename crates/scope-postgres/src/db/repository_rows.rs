use super::{
    collaboration_rows::{
        insert_repository_collaboration, load_repository_collaboration,
        save_repository_collaboration_delta,
    },
    dependency_analysis::enqueue_dependency_analysis_for_repository,
    entities,
    git_heads::advance_git_head,
    history_rows::{
        RepositoryHistoryDelta, insert_repository_history, insert_repository_live_files,
        load_repository_histories, save_repository_history_delta,
    },
    integer_columns::i64_to_u64,
    projection_read_models::{
        eager_projection_read_models_missing, fold_live_projection_read_models, repository_views,
    },
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait,
    IntoActiveModel, QueryFilter, QueryOrder, QuerySelect, Statement,
};
use std::collections::BTreeMap;
use {
    crate::error::PostgresError,
    scope_domain::{repo_config::REPO_CONFIG_VERSION, repository::Repository},
};

pub(super) async fn insert_repository<C>(conn: &C, repo: &Repository) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    entities::repository::Model::from_domain(repo)?
        .into_active_model()
        .insert(conn)
        .await?;
    insert_repository_fact_rows(conn, repo).await?;
    insert_repository_history(conn, &repo.graph, &repo.visibility_change_sets).await?;
    insert_repository_live_files(conn, &repo.record.id, &repo.live_files, &repo.policy).await?;
    insert_repository_collaboration(conn, &repo.collaboration).await?;
    fold_live_projection_read_models(conn, &repo.record.id, repo.record.content_version).await?;
    Ok(())
}

pub(super) async fn save_repository_delta<C>(
    conn: &C,
    before: &Repository,
    after: &Repository,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let content_changed = after.record.content_version != before.record.content_version;
    if !content_changed && !before.content_matches(after) {
        return Err(PostgresError::internal_message(
            "repository content changed without advancing its content version",
        ));
    }
    save_repository_rows(conn, before, after).await?;
    if content_changed {
        refresh_content_read_models(conn, after, now_unix).await?;
    }
    Ok(())
}

pub(super) async fn save_repository_rows<C>(
    conn: &C,
    before: &Repository,
    after: &Repository,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    if before.record.id != after.record.id {
        return Err(PostgresError::internal_message(
            "repository mutation cannot change repository identity",
        ));
    }
    if before.record.incarnation_id != after.record.incarnation_id {
        return Err(PostgresError::internal_message(
            "repository mutation cannot change repository incarnation",
        ));
    }
    if before.record.vcs_backend != after.record.vcs_backend {
        return Err(PostgresError::internal_message(
            "repository mutation cannot change the repository VCS backend",
        ));
    }
    if after.record.vcs_backend == scope_domain::repository::VcsBackend::Native
        && after.git_head.is_some()
    {
        return Err(PostgresError::conflict(
            "repository uses native Scope VCS and cannot store Git heads",
        ));
    }
    let before_row = entities::repository::Model::from_domain(before)?;
    let row = entities::repository::Model::from_domain(after)?;
    let mut active = row.clone().into_active_model();
    let mut row_changed = false;
    macro_rules! set_if_changed {
        ($field:ident, $before:expr, $after:expr) => {
            if $before != $after {
                active.$field = Set(row.$field.clone());
                row_changed = true;
            }
        };
    }
    set_if_changed!(owner_handle, before_row.owner_handle, row.owner_handle);
    set_if_changed!(name, before_row.name, row.name);
    set_if_changed!(description, before_row.description, row.description);
    set_if_changed!(website_url, before_row.website_url, row.website_url);
    set_if_changed!(owner_user_id, before_row.owner_user_id, row.owner_user_id);
    set_if_changed!(
        publication_state,
        before_row.publication_state,
        row.publication_state
    );
    set_if_changed!(
        change_version,
        before_row.change_version,
        row.change_version
    );
    set_if_changed!(
        content_version,
        before_row.content_version,
        row.content_version
    );
    set_if_changed!(repo_config, before_row.repo_config, row.repo_config);
    set_if_changed!(policy, before_row.policy, row.policy);
    if row_changed {
        let updated = entities::repository::Entity::update_many()
            .set(active)
            .filter(entities::repository::Column::Id.eq(row.id.clone()))
            .exec(conn)
            .await?;
        if updated.rows_affected != 1 {
            return Err(PostgresError::internal_message(
                "repository row disappeared during update",
            ));
        }
    }
    if before.repo_config.views() != after.repo_config.views() {
        super::request_rows::sync_open_audience(conn, &after.record.id, after.repo_config.views())
            .await?;
    }

    save_repository_fact_delta(conn, before, after).await?;
    save_repository_history_delta(
        conn,
        RepositoryHistoryDelta {
            before_graph: &before.graph,
            after_graph: &after.graph,
            before_visibility_change_sets: &before.visibility_change_sets,
            after_visibility_change_sets: &after.visibility_change_sets,
            before_live_files: &before.live_files,
            after_live_files: &after.live_files,
            before_policy: &before.policy,
            after_policy: &after.policy,
            history_rewritten: before.repo_config.history.rewrites
                != after.repo_config.history.rewrites,
        },
    )
    .await?;
    save_repository_collaboration_delta(
        conn,
        &after.record.id,
        &before.collaboration,
        &after.collaboration,
    )
    .await
}

pub(super) async fn refresh_content_read_models<C>(
    conn: &C,
    repo: &Repository,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    fold_live_projection_read_models(conn, &repo.record.id, repo.record.content_version).await?;
    enqueue_dependency_analysis_for_repository(conn, repo, now_unix).await
}

async fn insert_repository_fact_rows<C>(conn: &C, repo: &Repository) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let repo_id = repo.record.id.clone();

    if let Some(token) = repo.first_push_token.as_ref() {
        entities::repository_first_push_token::Model::from_domain(&repo_id, token)?
            .into_active_model()
            .insert(conn)
            .await?;
    }
    if let Some(token) = repo.git_push_token.as_ref() {
        entities::repository_git_push_token::Model::from_domain(&repo_id, token)?
            .into_active_model()
            .insert(conn)
            .await?;
    }
    if let Some(head) = repo.git_head.as_ref() {
        entities::git_head::Model::from_domain(&repo_id, head)?
            .into_active_model()
            .insert(conn)
            .await?;
    }

    Ok(())
}

async fn save_repository_fact_delta<C>(
    conn: &C,
    before: &Repository,
    after: &Repository,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let repo_id = &after.record.id;
    if before.first_push_token != after.first_push_token {
        entities::repository_first_push_token::Entity::delete_by_id(repo_id.clone())
            .exec(conn)
            .await?;
        if let Some(token) = &after.first_push_token {
            entities::repository_first_push_token::Model::from_domain(repo_id, token)?
                .into_active_model()
                .insert(conn)
                .await?;
        }
    }
    if before.git_push_token != after.git_push_token {
        entities::repository_git_push_token::Entity::delete_by_id(repo_id.clone())
            .exec(conn)
            .await?;
        if let Some(token) = &after.git_push_token {
            entities::repository_git_push_token::Model::from_domain(repo_id, token)?
                .into_active_model()
                .insert(conn)
                .await?;
        }
    }
    if before.git_head != after.git_head {
        match &after.git_head {
            Some(head) => advance_git_head(conn, repo_id, before.git_head.as_ref(), head).await?,
            None => {
                entities::git_head::Entity::delete_by_id(repo_id.clone())
                    .exec(conn)
                    .await?;
            }
        }
    }
    Ok(())
}

pub(super) async fn load_repository_facts<C>(
    conn: &C,
    repo_ids: &[String],
) -> Result<BTreeMap<String, entities::RepositoryFacts>, PostgresError>
where
    C: ConnectionTrait,
{
    let mut facts = repo_ids
        .iter()
        .map(|repo_id| (repo_id.clone(), entities::RepositoryFacts::default()))
        .collect::<BTreeMap<String, entities::RepositoryFacts>>();
    if repo_ids.is_empty() {
        return Ok(facts);
    }

    let first_push_tokens = entities::repository_first_push_token::Entity::find()
        .filter(entities::repository_first_push_token::Column::RepoId.is_in(repo_ids.to_vec()))
        .order_by_asc(entities::repository_first_push_token::Column::RepoId)
        .all(conn)
        .await?;
    for row in first_push_tokens {
        let repo_id = row.repo_id.clone();
        facts.entry(repo_id).or_default().first_push_token = Some(row.try_into_domain()?);
    }

    let git_push_tokens = entities::repository_git_push_token::Entity::find()
        .filter(entities::repository_git_push_token::Column::RepoId.is_in(repo_ids.to_vec()))
        .order_by_asc(entities::repository_git_push_token::Column::RepoId)
        .all(conn)
        .await?;
    for row in git_push_tokens {
        let repo_id = row.repo_id.clone();
        facts.entry(repo_id).or_default().git_push_token = Some(row.try_into_domain()?);
    }

    let git_heads = entities::git_head::Entity::find()
        .filter(entities::git_head::Column::RepoId.is_in(repo_ids.to_vec()))
        .order_by_asc(entities::git_head::Column::RepoId)
        .all(conn)
        .await?;
    for row in git_heads {
        let repo_id = row.repo_id.clone();
        facts.entry(repo_id).or_default().git_head = Some(row.try_into_domain()?);
    }

    Ok(facts)
}

pub(super) async fn repository_from_model<C>(
    conn: &C,
    repository: entities::repository::Model,
) -> Result<Repository, PostgresError>
where
    C: ConnectionTrait,
{
    let repo_id = repository.id.clone();
    let repo_ids = [repo_id.clone()];
    let facts = load_repository_facts(conn, &repo_ids)
        .await?
        .remove(&repo_id)
        .ok_or_else(|| {
            PostgresError::internal_message(format!("repository facts missing for {repo_id}"))
        })?;
    let history = load_repository_histories(conn, &repo_ids)
        .await?
        .remove(&repo_id)
        .ok_or_else(|| {
            PostgresError::internal_message(format!("repository history missing for {repo_id}"))
        })?;
    let collaboration = load_repository_collaboration(conn, &repo_id).await?;
    let mut repository = repository.try_into_domain(facts, collaboration, history)?;
    if repository.record.vcs_backend == scope_domain::repository::VcsBackend::Native {
        repository.git_head = None;
    }
    Ok(repository)
}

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
        if !super::git_push_reads::live_file_labels_drifted(conn, &repo_id, &policy, &config)
            .await?
        {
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
        let content_version = i64_to_u64(content_version, "repository content version")?;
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
