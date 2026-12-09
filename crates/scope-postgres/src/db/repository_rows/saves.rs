use crate::{
    db::{collaboration_rows::save_repository_collaboration_delta, entities},
    error::PostgresError,
};
use scope_domain::{repository::Repository, views::Views};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, IntoActiveModel,
    QueryFilter, Statement,
};

pub(in crate::db) async fn save_repository_delta<C>(
    conn: &C,
    before: &Repository,
    after: &Repository,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    save_repository_rows(conn, before, after).await?;
    if after.record.content_version != before.record.content_version {
        crate::db::dependency_analysis::enqueue_dependency_analysis_for_repository(
            conn, after, now_unix,
        )
        .await?;
    }
    Ok(())
}

pub(in crate::db) async fn save_repository_rows<C>(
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
        sync_open_audience(conn, &after.record.id, after.repo_config.views()).await?;
    }
    save_repository_collaboration_delta(
        conn,
        &after.record.id,
        &before.collaboration,
        &after.collaboration,
    )
    .await
}

async fn sync_open_audience<C>(conn: &C, repo_id: &str, views: &Views) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE scope_requests
         SET is_open_audience = audience IS NOT DISTINCT FROM $2
         WHERE repo_id = $1
           AND is_open_audience IS DISTINCT FROM (audience IS NOT DISTINCT FROM $2)",
        [
            repo_id.into(),
            views.anyone().map(|view| view.as_str().to_string()).into(),
        ],
    ))
    .await?;
    Ok(())
}
