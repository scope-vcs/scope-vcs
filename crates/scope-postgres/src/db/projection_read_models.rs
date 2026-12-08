use super::{
    entities,
    integer_columns::{i64_to_u64, u64_to_i64},
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    Select,
};
use std::collections::{BTreeMap, BTreeSet};
use {
    crate::error::PostgresError,
    scope_domain::{
        policy::ScopePath,
        projection::LabelledFiles,
        projection_views::{ProjectionViewFile, ProjectionViewFileContent},
        repo_config::RepoConfig,
        repo_control::{LEGACY_REPO_RULES_PATH, REPO_CONTROL_PREFIX, REPO_CONTROL_ROOT},
        requests::RequestViewMains,
        views::{ViewId, Views},
    },
};

mod fold;

pub(super) use fold::fold_live_projection_read_models;
pub(super) use fold::{build_projection_read_model, eager_views};

pub(super) enum ProjectionFileLookup {
    Found(ProjectionViewFileContent),
    Missing,
    NotReady,
}

pub(super) async fn repository_views<C: ConnectionTrait>(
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

fn view_condition(views: &Views, view: &ViewId) -> Condition {
    if views.is_full(view) {
        return Condition::all();
    }
    let labels = views
        .view_zones(view)
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    Condition::any()
        .add(entities::projection_file::Column::Path.eq(LEGACY_REPO_RULES_PATH))
        .add(
            Condition::all()
                .add(entities::projection_file::Column::Visibility.is_in(labels))
                .add(entities::projection_file::Column::Path.ne(REPO_CONTROL_ROOT))
                .add(
                    entities::projection_file::Column::Path
                        .not_like(format!("{REPO_CONTROL_PREFIX}%")),
                ),
        )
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
) -> Result<BTreeMap<String, Vec<scope_git::ProjectionTreeDirectory>>, PostgresError>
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

pub(super) async fn eager_projection_read_models_missing<C>(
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

pub(super) async fn load_live_projection_file_for_view<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    view: &ViewId,
    path: &ScopePath,
) -> Result<ProjectionFileLookup, PostgresError>
where
    C: ConnectionTrait,
{
    if live_projection_read_model(conn, repo_id, repo_version, view)
        .await?
        .is_none()
    {
        return Ok(ProjectionFileLookup::NotReady);
    }
    let row = entities::projection_file::Entity::find_by_id((
        repo_id.to_string(),
        entities::projection_file::projection_file_path_key(path),
    ))
    .filter(entities::projection_file::Column::Path.eq(path.as_str().to_string()))
    .one(conn)
    .await?;
    match row {
        Some(row) => {
            let content = row.try_into_content()?;
            if repository_views(conn, repo_id).await?.shows(
                view,
                &content.file.path,
                &content.file.label,
            ) {
                Ok(ProjectionFileLookup::Found(content))
            } else {
                Ok(ProjectionFileLookup::Missing)
            }
        }
        None => Ok(ProjectionFileLookup::Missing),
    }
}

pub(super) async fn load_live_projection_files_for_view<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    view: &ViewId,
) -> Result<Option<Vec<ProjectionViewFile>>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(model) = live_projection_read_model(conn, repo_id, repo_version, view).await? else {
        return Ok(None);
    };
    let views = repository_views(conn, repo_id).await?;
    let rows = entities::projection_file::Entity::find()
        .filter(entities::projection_file::Column::RepoId.eq(repo_id.to_string()))
        .filter(view_condition(&views, view))
        .order_by_asc(entities::projection_file::Column::Path)
        .all(conn)
        .await?;
    let expected_file_count = usize::try_from(model.file_count)
        .map_err(|_| PostgresError::internal_message("projection file count cannot be negative"))?;
    if rows.len() != expected_file_count {
        return Ok(None);
    }

    let mut files = Vec::with_capacity(rows.len());
    for row in rows {
        let row_path = row.path.clone();
        match row.try_into_view() {
            Ok(file) => files.push(file),
            Err(error) => {
                tracing::warn!(
                    repo_id,
                    path = %row_path,
                    error = %error.message,
                    "ignoring invalid projection read-model row"
                );
                return Ok(None);
            }
        }
    }
    Ok(Some(files))
}

pub(super) async fn load_live_projection_file_sizes_for_view<C>(
    conn: &C,
    repo_id: &str,
    repo_version: u64,
    view: &ViewId,
) -> Result<Option<Vec<(String, u64)>>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(model) = live_projection_read_model(conn, repo_id, repo_version, view).await? else {
        return Ok(None);
    };
    let views = repository_views(conn, repo_id).await?;
    let rows = entities::projection_file::Entity::find()
        .select_only()
        .column(entities::projection_file::Column::Path)
        .column(entities::projection_file::Column::SizeBytes)
        .filter(entities::projection_file::Column::RepoId.eq(repo_id.to_string()))
        .filter(view_condition(&views, view))
        .into_tuple::<(String, i64)>()
        .all(conn)
        .await?;
    if i64::try_from(rows.len()) != Ok(model.file_count) {
        return Ok(None);
    }
    rows.into_iter()
        .map(|(path, size)| Ok((path, i64_to_u64(size, "projection file size")?)))
        .collect::<Result<_, _>>()
        .map(Some)
}

#[cfg(test)]
mod tests;
