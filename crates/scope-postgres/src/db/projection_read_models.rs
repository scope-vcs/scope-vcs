use super::{entities, integer_columns::u64_to_i64};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, Select};
use std::collections::{BTreeMap, BTreeSet};
use {
    crate::error::PostgresError,
    scope_domain::{
        policy::ScopePath,
        projection::LabelledFiles,
        repo_config::RepoConfig,
        requests::RequestViewMains,
        views::{ViewId, Views},
    },
};

mod fold;

pub(crate) use fold::fold_live_projection_read_models;
pub(crate) mod identity;
pub(super) use fold::{build_projection_read_model, eager_views};

pub(crate) async fn repository_views<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Views, PostgresError> {
    let repo_config = entities::repository::Entity::find_by_id(repo_id.to_string())
        .select_only()
        .column(entities::repository::Column::RepoConfig)
        .into_tuple::<serde_json::Value>()
        .one(conn)
        .await?
        .ok_or_else(|| PostgresError::internal_message("repository is missing"))?;
    let config: RepoConfig = super::decode_json(repo_config)?;
    Ok(config.views)
}

pub(super) async fn reset_live_projection_read_models<C>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    entities::projection_read_model::Entity::delete_many()
        .filter(entities::projection_read_model::Column::RepoId.eq(repo_id.to_string()))
        .exec(conn)
        .await?;
    super::history_reads::delete_history_payloads(conn, repo_id).await?;
    entities::projection_file::Entity::delete_many()
        .filter(entities::projection_file::Column::RepoId.eq(repo_id.to_string()))
        .exec(conn)
        .await?;
    Ok(())
}

const PROJECTION_KEY_BATCH_SIZE: usize = 1_000;

async fn rows_with_keys<C, E>(
    conn: &C,
    query: Select<E>,
    column: E::Column,
    keys: Option<Vec<String>>,
) -> Result<Vec<E::Model>, PostgresError>
where
    C: ConnectionTrait,
    E: EntityTrait,
{
    let Some(keys) = keys else {
        return Ok(query.all(conn).await?);
    };
    let mut rows = Vec::with_capacity(keys.len());
    for keys in keys.chunks(PROJECTION_KEY_BATCH_SIZE) {
        rows.extend(
            query
                .clone()
                .filter(column.is_in(keys.to_vec()))
                .all(conn)
                .await?,
        );
    }
    Ok(rows)
}

async fn load_projection_files<C>(
    conn: &C,
    repo_id: &str,
    paths: Option<&BTreeSet<ScopePath>>,
) -> Result<LabelledFiles, PostgresError>
where
    C: ConnectionTrait,
{
    rows_with_keys(
        conn,
        entities::projection_file::Entity::find()
            .filter(entities::projection_file::Column::RepoId.eq(repo_id.to_string())),
        entities::projection_file::Column::PathKey,
        paths.map(|paths| {
            paths
                .iter()
                .map(entities::projection_file::projection_file_path_key)
                .collect()
        }),
    )
    .await?
    .into_iter()
    .map(|row| {
        let content = row.try_into_content()?;
        Ok((content.file.path, (content.blob, content.file.label)))
    })
    .collect()
}

pub(super) async fn load_projection_trees<C>(
    conn: &C,
    repo_id: &str,
    audiences: impl IntoIterator<Item = String>,
    directories: Option<&BTreeSet<String>>,
) -> Result<
    BTreeMap<String, Vec<crate::db::projection_read_models::identity::ProjectionTreeDirectory>>,
    PostgresError,
>
where
    C: ConnectionTrait,
{
    let mut trees = BTreeMap::<String, Vec<_>>::new();
    for row in rows_with_keys(
        conn,
        entities::projection_tree::Entity::find()
            .filter(entities::projection_tree::Column::RepoId.eq(repo_id.to_string()))
            .filter(entities::projection_tree::Column::Audience.is_in(audiences)),
        entities::projection_tree::Column::PathKey,
        directories.map(|directories| {
            directories
                .iter()
                .map(|path| entities::projection_tree::projection_tree_path_key(path))
                .collect()
        }),
    )
    .await?
    {
        trees
            .entry(row.audience.clone())
            .or_default()
            .push(row.into_directory());
    }
    Ok(trees)
}

pub(crate) async fn eager_projection_read_models_missing<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    views: &Views,
) -> Result<bool, PostgresError>
where
    C: ConnectionTrait,
{
    for view in eager_views(conn, repo_id, views).await? {
        if live_projection_read_model(conn, repo_id, repo_version, &view)
            .await?
            .is_none()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn live_projection_read_model<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    view: &ViewId,
) -> Result<Option<entities::projection_read_model::Model>, PostgresError>
where
    C: ConnectionTrait,
{
    let repo_version = u64_to_i64(repo_version, "repository version")?;
    Ok(entities::projection_read_model::Entity::find_by_id((
        repo_id.to_string(),
        view.as_str().to_string(),
    ))
    .one(conn)
    .await?
    .filter(|row| row.current() && row.repo_version == repo_version))
}

pub(super) fn live_request_view_mains<'a>(
    rows: impl IntoIterator<Item = &'a entities::projection_read_model::Model>,
    repo_version: u64,
    views: &Views,
) -> RequestViewMains {
    RequestViewMains::new(
        views,
        rows.into_iter()
            .filter(|row| row.current() && u64::try_from(row.repo_version) == Ok(repo_version))
            .filter_map(|row| Some((ViewId::parse(&row.audience).ok()?, row.head_oid.clone()?))),
    )
}

pub(super) async fn request_view_mains<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    views: &Views,
) -> Result<RequestViewMains, PostgresError>
where
    C: ConnectionTrait,
{
    if super::native_vcs::is_native(conn, repo_id).await? {
        return super::native_vcs::view_mains(conn, repo_id, views).await;
    }
    let rows = entities::projection_read_model::Entity::find()
        .filter(entities::projection_read_model::Column::RepoId.eq(repo_id.to_string()))
        .all(conn)
        .await?;
    Ok(live_request_view_mains(&rows, repo_version, views))
}

#[cfg(test)]
mod tests;
