use super::{
    RepositoryStore, begin_metadata_read_snapshot, entities,
    history_rows::{LiveFiles, RepositoryProjectionSource, load_repository_projection_sources},
    integer_columns::i64_to_u64,
    projection_read_models::load_projection_trees,
};
use crate::error::PostgresError;
use scope_domain::{
    content::SourceBlob,
    policy::{LabelRule, ScopePath},
    projection::ProjectionCursor,
    repository::{
        RepositoryIncarnation,
        main_tip::{MainTip, MainVersion},
        repo_id,
    },
    views::ViewId,
};
use scope_git::ProjectionTreeDirectory;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, QueryResult, Statement, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct MergeLiveFiles {
    pub main: MainVersion,
    pub files: BTreeMap<ScopePath, SourceBlob>,
    pub rules: Vec<LabelRule>,
}

#[derive(Clone, Debug)]
pub struct MergeProjection {
    pub main: MainVersion,
    pub cursor: ProjectionCursor,
    pub head_oid: Option<String>,
    pub root_tree_oid: Option<String>,
    pub trees: Vec<ProjectionTreeDirectory>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredProjection {
    pub repo_version: u64,
    pub head_oid: Option<String>,
    pub root_tree_oid: Option<String>,
    pub trees: Vec<ProjectionTreeDirectory>,
}

const MAIN_COLUMNS: &str = "repository.content_version AS main_content_version, \
     head.head_oid AS main_head_oid";
const MAIN_SOURCE: &str = "scope_repositories repository \
     LEFT JOIN scope_git_heads head ON head.repo_id = repository.id \
       AND repository.vcs_backend <> 'native'";

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_main"))]
    pub async fn merge_main(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<Option<MainTip>, PostgresError> {
        merge_main_tx(self.db.as_ref(), &repo_id(owner, name)).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_live_files", paths = paths.len()))]
    pub async fn merge_live_files(
        &self,
        incarnation: &RepositoryIncarnation,
        paths: &[ScopePath],
    ) -> Result<MergeLiveFiles, PostgresError> {
        merge_live_files_tx(self.db.as_ref(), incarnation, paths).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_projection", directories = directories.len()))]
    pub async fn merge_projection(
        &self,
        incarnation: &RepositoryIncarnation,
        view: &ViewId,
        directories: &BTreeSet<String>,
    ) -> Result<Option<MergeProjection>, PostgresError> {
        merge_projection_tx(self.db.as_ref(), incarnation, view, directories).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_projection_source"))]
    pub async fn merge_projection_source(
        &self,
        incarnation: &RepositoryIncarnation,
    ) -> Result<(MainVersion, RepositoryProjectionSource), PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let main = main_rows(&tx, incarnation, "", "", Vec::new())
            .await?
            .first()
            .map(main_version)
            .transpose()?
            .ok_or_else(recreated)?;
        let repo_ids = [incarnation.repository_id().to_string()];
        let source = load_repository_projection_sources(&tx, &repo_ids)
            .await?
            .remove(&repo_ids[0])
            .ok_or_else(|| PostgresError::internal_message("repository history missing"))?;
        tx.commit().await?;
        Ok((main, source))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl RepositoryStore {
    pub async fn stored_projections_for_tests(
        &self,
        repo_id: &str,
    ) -> Result<BTreeMap<ViewId, StoredProjection>, PostgresError> {
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        let rows = entities::projection_read_model::Entity::find()
            .filter(entities::projection_read_model::Column::RepoId.eq(repo_id))
            .all(self.db.as_ref())
            .await?;
        let mut trees = load_projection_trees(
            self.db.as_ref(),
            repo_id,
            rows.iter()
                .map(|row| row.audience.clone())
                .collect::<Vec<_>>(),
            None,
        )
        .await?;
        rows.into_iter()
            .map(|row| {
                let mut stored = trees.remove(&row.audience).unwrap_or_default();
                stored.sort_by(|left, right| left.path.cmp(&right.path));
                Ok((
                    ViewId::parse(&row.audience).map_err(PostgresError::internal)?,
                    StoredProjection {
                        repo_version: i64_to_u64(row.repo_version, "projection version")?,
                        head_oid: row.head_oid,
                        root_tree_oid: row.root_tree_oid,
                        trees: stored,
                    },
                ))
            })
            .collect()
    }
}

pub(super) async fn merge_main_tx<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Option<MainTip>, PostgresError> {
    let Some(row) = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT repository.*, head.head_oid AS head_oid, \
                head.push_sequence AS head_push_sequence, \
                head.change_version AS head_change_version, \
                head.frontier_digest AS head_frontier_digest \
             FROM scope_repositories repository \
             LEFT JOIN scope_git_heads head ON head.repo_id = repository.id \
               AND repository.vcs_backend <> 'native' \
             WHERE repository.id = $1",
            [repo_id.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let git_head = match row.try_get::<Option<String>>("", "head_oid")? {
        Some(head_oid) => Some(
            entities::git_head::Model {
                repo_id: repo_id.to_string(),
                head_oid,
                push_sequence: row.try_get("", "head_push_sequence")?,
                change_version: row.try_get("", "head_change_version")?,
                frontier_digest: row.try_get("", "head_frontier_digest")?,
            }
            .try_into_domain()?,
        ),
        None => None,
    };
    entities::repository::Model::from_query_result(&row, "")?
        .into_main_tip(git_head)
        .map(Some)
}

pub(super) async fn merge_live_files_tx<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    paths: &[ScopePath],
) -> Result<MergeLiveFiles, PostgresError> {
    let rows = main_rows(
        conn,
        incarnation,
        ", live.path AS live_path, live.content AS live_content, live.view AS live_view",
        "LEFT JOIN scope_live_files live ON live.repo_id = repository.id \
         AND live.path = ANY($3::text[])",
        vec![
            paths
                .iter()
                .map(|path| path.as_str().to_string())
                .collect::<Vec<_>>()
                .into(),
        ],
    )
    .await?;
    let main = rows
        .first()
        .map(main_version)
        .transpose()?
        .ok_or_else(recreated)?;
    let mut files = LiveFiles::default();
    for row in &rows {
        let Some(path) = row.try_get::<Option<String>>("", "live_path")? else {
            continue;
        };
        files.insert(entities::live_file::Model {
            repo_id: incarnation.repository_id().to_string(),
            path,
            content: row.try_get("", "live_content")?,
            view: row.try_get("", "live_view")?,
        })?;
    }
    Ok(MergeLiveFiles {
        main,
        files: files.files,
        rules: files.rules,
    })
}

pub(super) async fn merge_projection_tx<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    view: &ViewId,
    directories: &BTreeSet<String>,
) -> Result<Option<MergeProjection>, PostgresError> {
    let rows = main_rows(
        conn,
        incarnation,
        ", model.*, tree.path AS tree_path, tree.entries AS tree_entries",
        "LEFT JOIN scope_projection_read_models model \
         ON model.repo_id = repository.id AND model.audience = $3 \
         LEFT JOIN scope_projection_trees tree \
         ON tree.repo_id = model.repo_id AND tree.audience = model.audience \
         AND tree.path_key = ANY($4::text[])",
        vec![
            view.as_str().into(),
            directories
                .iter()
                .map(|path| entities::projection_tree::projection_tree_path_key(path))
                .collect::<Vec<_>>()
                .into(),
        ],
    )
    .await?;
    let row = rows.first().ok_or_else(recreated)?;
    let main = main_version(row)?;
    if row.try_get::<Option<String>>("", "audience")?.is_none() {
        return Ok(None);
    }
    let model = entities::projection_read_model::Model::from_query_result(row, "")?;
    if !model.current() || u64::try_from(model.repo_version) != Ok(main.content_version) {
        return Ok(None);
    }
    let mut trees = Vec::new();
    for row in &rows {
        if let Some(path) = row.try_get::<Option<String>>("", "tree_path")? {
            trees.push(ProjectionTreeDirectory {
                path,
                entries: row.try_get("", "tree_entries")?,
            });
        }
    }
    Ok(Some(MergeProjection {
        cursor: model.projection_cursor()?,
        head_oid: model.head_oid,
        root_tree_oid: model.root_tree_oid,
        main,
        trees,
    }))
}

async fn main_rows<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    columns: &str,
    joined: &str,
    values: Vec<Value>,
) -> Result<Vec<QueryResult>, PostgresError> {
    let values = [
        incarnation.repository_id().into(),
        incarnation.incarnation_id().into(),
    ]
    .into_iter()
    .chain(values);
    Ok(conn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT {MAIN_COLUMNS}{columns} FROM {MAIN_SOURCE} {joined} \
                 WHERE repository.id = $1 AND repository.incarnation_id = $2"
            ),
            values,
        ))
        .await?)
}

fn main_version(row: &QueryResult) -> Result<MainVersion, PostgresError> {
    Ok(MainVersion {
        content_version: i64_to_u64(
            row.try_get("", "main_content_version")?,
            "repository content version",
        )?,
        head_oid: row.try_get("", "main_head_oid")?,
    })
}

fn recreated() -> PostgresError {
    PostgresError::conflict("repository was recreated; retry")
}

#[cfg(test)]
mod tests;
