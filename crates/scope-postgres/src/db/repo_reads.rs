use super::{
    RepositoryStore, begin_metadata_read_snapshot, entities,
    integer_columns::i64_to_u64,
    landing_files::repository_landing_file,
    projection_read_models::{
        ProjectionFileLookup, load_live_projection_file_for_view,
        load_live_projection_file_sizes_for_view, load_live_projection_files_for_view,
    },
    repository_from_model,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder,
    QuerySelect,
};
use std::collections::BTreeMap;
use {
    crate::error::PostgresError,
    scope_domain::{
        landing_file::{REPOSITORY_LANDING_FILE_PATH, RepositoryLandingFile},
        policy::ScopePath,
        projection_views::{
            ProjectionViewFile, ProjectionViewFileContent, has_visible_projected_non_control_files,
            projected_file_content as domain_projected_file_content,
            projected_file_contents as domain_projected_file_contents,
            projected_files as domain_projected_files,
        },
        repository::access::{
            RepositoryAccess, RepositoryActor, can_read_repository, repository_access_for_user_id,
        },
        repository::collaboration::RepositoryMemberPermissions,
        repository::{RepoLifecycleState, Repository, VcsBackend, repo_id},
        views::{ViewId, Views},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoSummaryRead {
    pub open_request_count: usize,
    pub id: String,
    pub owner_handle: String,
    pub name: String,
    pub description: Option<String>,
    pub website_url: Option<String>,
    pub lifecycle_state: RepoLifecycleState,
    pub vcs_backend: VcsBackend,
    pub change_version: u64,
    pub content_version: u64,
    pub access: RepositoryAccess,
    pub views: Views,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerProfileRead {
    pub handle: String,
    pub repositories: Vec<RepoSummaryRead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoLiveFileWithLandingContent {
    pub projected: ProjectionViewFileContent,
    pub landing_file: Option<RepositoryLandingFile>,
}

#[derive(Clone, Debug, FromQueryResult)]
struct RepoReadRow {
    id: String,
    owner_handle: String,
    name: String,
    description: Option<String>,
    website_url: Option<String>,
    owner_user_id: String,
    publication_state: String,
    vcs_backend: String,
    change_version: i64,
    content_version: i64,
    repo_config: serde_json::Value,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "current_repository_views"))]
    pub async fn current_repository_views(&self, repo_id: &str) -> Result<Views, PostgresError> {
        super::projection_read_models::repository_views(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository"))]
    pub async fn repository(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<Option<Repository>, PostgresError> {
        let id = repo_id(owner, name);
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let repo = match entities::repository::Entity::find_by_id(id)
            .one(&tx)
            .await?
        {
            Some(repo) => Some(repository_from_model(&tx, repo).await?),
            None => None,
        };
        tx.commit().await?;
        Ok(repo)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "owner_profile"))]
    pub async fn owner_profile(
        &self,
        handle: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<OwnerProfileRead>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let profile = owner_profile_tx(&tx, handle, viewer_user_id).await?;
        tx.commit().await?;
        Ok(profile)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repo_summary"))]
    pub async fn repo_summary(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<RepoSummaryRead>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let summary = repo_summary_tx(&tx, owner, name, viewer_user_id).await?;
        tx.commit().await?;
        Ok(summary)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repo_live_files"))]
    pub async fn repo_live_files(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
        view: Option<&ViewId>,
    ) -> Result<Option<Vec<ProjectionViewFile>>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let files = repo_live_files_tx(&tx, owner, name, viewer_user_id, view).await?;
        tx.commit().await?;
        Ok(files)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repo_live_file_sizes"))]
    pub async fn repo_live_file_sizes(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
        view: Option<&ViewId>,
    ) -> Result<Option<Vec<(String, u64)>>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let sizes = repo_live_file_sizes_tx(&tx, owner, name, viewer_user_id, view).await?;
        tx.commit().await?;
        Ok(sizes)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repo_live_file_with_landing_content"))]
    pub async fn repo_live_file_with_landing_content(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
        view: Option<&ViewId>,
        path: &ScopePath,
    ) -> Result<Option<RepoLiveFileWithLandingContent>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let content =
            repo_live_file_with_landing_content_tx(&tx, owner, name, viewer_user_id, view, path)
                .await?;
        tx.commit().await?;
        Ok(content)
    }
}

async fn owner_profile_tx<C>(
    conn: &C,
    handle: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<OwnerProfileRead>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(owner) = entities::user::Entity::find()
        .filter(entities::user::Column::Handle.eq(handle.to_string()))
        .one(conn)
        .await?
    else {
        return Ok(None);
    };

    let rows = repo_read_rows_for_owner(conn, &owner.id).await?;
    let member_permissions = member_permissions_for_rows(conn, &rows, viewer_user_id).await?;
    let mut repositories = Vec::new();
    for row in rows {
        let permissions = member_permissions.get(&row.id).cloned();
        let access = access_for_row(&row, viewer_user_id, permissions)?;
        if let Some(summary) = summary_for_viewer_row(conn, row, access).await? {
            repositories.push(summary);
        }
    }
    load_open_request_counts(conn, &mut repositories).await?;
    repositories.sort_by(|left, right| left.id.cmp(&right.id));

    Ok(Some(OwnerProfileRead {
        handle: owner.handle,
        repositories,
    }))
}

async fn repo_summary_tx<C>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<RepoSummaryRead>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some((row, access)) = readable_repo_row(conn, owner, name, viewer_user_id).await? else {
        return Ok(None);
    };
    let mut summary = summary_from_row(row, access)?;
    load_open_request_counts(conn, std::slice::from_mut(&mut summary)).await?;
    Ok(Some(summary))
}

async fn repo_live_files_tx<C>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
    requested_view: Option<&ViewId>,
) -> Result<Option<Vec<ProjectionViewFile>>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some((row, access)) = readable_repo_row(conn, owner, name, viewer_user_id).await? else {
        return Ok(None);
    };

    let view = readable_view(&access, &row.views()?, requested_view)?;
    if let Some(files) =
        load_live_projection_files_for_view(conn, &row.id, row.content_version()?, view).await?
    {
        return Ok(Some(files));
    }

    let repo = hydrate_repo_from_row_id(conn, &row.id).await?;
    Ok(Some(domain_projected_files(
        &repo,
        repo.repo_config.views(),
        view,
    )))
}

async fn repo_live_file_sizes_tx<C>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
    requested_view: Option<&ViewId>,
) -> Result<Option<Vec<(String, u64)>>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some((row, access)) = readable_repo_row(conn, owner, name, viewer_user_id).await? else {
        return Ok(None);
    };

    let view = readable_view(&access, &row.views()?, requested_view)?;
    if let Some(sizes) =
        load_live_projection_file_sizes_for_view(conn, &row.id, row.content_version()?, view)
            .await?
    {
        return Ok(Some(sizes));
    }

    let repo = hydrate_repo_from_row_id(conn, &row.id).await?;
    Ok(Some(
        domain_projected_file_contents(&repo, repo.repo_config.views(), view)
            .into_iter()
            .map(|content| {
                (
                    content.file.path.as_str().to_string(),
                    content.blob.size_bytes,
                )
            })
            .collect(),
    ))
}

async fn repo_live_file_with_landing_content_tx<C>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
    requested_view: Option<&ViewId>,
    path: &ScopePath,
) -> Result<Option<RepoLiveFileWithLandingContent>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some((row, access)) = readable_repo_row(conn, owner, name, viewer_user_id).await? else {
        return Ok(None);
    };
    let view = readable_view(&access, &row.views()?, requested_view)?;
    let lookup =
        load_live_projection_file_for_view(conn, &row.id, row.content_version()?, view, path)
            .await?;
    let content = match lookup {
        ProjectionFileLookup::Found(content) => Some(content),
        ProjectionFileLookup::Missing => None,
        ProjectionFileLookup::NotReady => {
            let repo = hydrate_repo_from_row_id(conn, &row.id).await?;
            domain_projected_file_content(&repo, repo.repo_config.views(), view, path)
        }
    };
    let Some(projected) = content else {
        return Ok(None);
    };
    let landing_file = if path.as_str() == REPOSITORY_LANDING_FILE_PATH {
        repository_landing_file(conn, &row.id).await?
    } else {
        None
    };
    Ok(Some(RepoLiveFileWithLandingContent {
        projected,
        landing_file,
    }))
}

fn readable_view<'a>(
    access: &'a RepositoryAccess,
    views: &Views,
    requested: Option<&'a ViewId>,
) -> Result<&'a ViewId, PostgresError> {
    match requested.or(access.reader_view()) {
        Some(view) if access.can_read_view(views, view) => Ok(view),
        Some(_) | None => Err(PostgresError::permission_denied("view access required")),
    }
}

async fn repo_read_row_by_owner_name<C>(
    conn: &C,
    owner: &str,
    name: &str,
) -> Result<Option<RepoReadRow>, PostgresError>
where
    C: ConnectionTrait,
{
    let id = repo_id(owner, name);
    repo_read_query()
        .filter(entities::repository::Column::Id.eq(id))
        .into_model::<RepoReadRow>()
        .one(conn)
        .await
        .map_err(PostgresError::internal)
}

async fn repo_read_rows_for_owner<C>(
    conn: &C,
    user_id: &str,
) -> Result<Vec<RepoReadRow>, PostgresError>
where
    C: ConnectionTrait,
{
    repo_read_query()
        .filter(entities::repository::Column::OwnerUserId.eq(user_id.to_string()))
        .order_by_asc(entities::repository::Column::Id)
        .into_model::<RepoReadRow>()
        .all(conn)
        .await
        .map_err(PostgresError::internal)
}

fn repo_read_query() -> sea_orm::Select<entities::repository::Entity> {
    entities::repository::Entity::find()
        .select_only()
        .column(entities::repository::Column::Id)
        .column(entities::repository::Column::OwnerHandle)
        .column(entities::repository::Column::Name)
        .column(entities::repository::Column::Description)
        .column(entities::repository::Column::WebsiteUrl)
        .column(entities::repository::Column::OwnerUserId)
        .column(entities::repository::Column::PublicationState)
        .column(entities::repository::Column::VcsBackend)
        .column(entities::repository::Column::ChangeVersion)
        .column(entities::repository::Column::ContentVersion)
        .column(entities::repository::Column::RepoConfig)
}

async fn member_permissions_for_viewer<C>(
    conn: &C,
    row: &RepoReadRow,
    viewer_user_id: Option<&str>,
) -> Result<Option<RepositoryMemberPermissions>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(user_id) = viewer_user_id else {
        return Ok(None);
    };
    if user_id == row.owner_user_id {
        return Ok(None);
    }
    let Some(member) = entities::repository_member::Entity::find()
        .filter(entities::repository_member::Column::RepoId.eq(row.id.clone()))
        .filter(entities::repository_member::Column::UserId.eq(user_id.to_string()))
        .one(conn)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(member.try_into_domain()?.permissions))
}

async fn member_permissions_for_rows<C>(
    conn: &C,
    rows: &[RepoReadRow],
    viewer_user_id: Option<&str>,
) -> Result<BTreeMap<String, RepositoryMemberPermissions>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(user_id) = viewer_user_id else {
        return Ok(BTreeMap::new());
    };
    let repo_ids = rows
        .iter()
        .filter(|row| row.owner_user_id != user_id)
        .map(|row| row.id.clone())
        .collect::<Vec<_>>();
    if repo_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let members = entities::repository_member::Entity::find()
        .filter(entities::repository_member::Column::RepoId.is_in(repo_ids))
        .filter(entities::repository_member::Column::UserId.eq(user_id.to_string()))
        .all(conn)
        .await?;

    let mut permissions = BTreeMap::new();
    for member in members {
        permissions.insert(
            member.repo_id.clone(),
            member.try_into_domain()?.permissions,
        );
    }
    Ok(permissions)
}

async fn hydrate_repo_from_row_id<C>(conn: &C, repo_id: &str) -> Result<Repository, PostgresError>
where
    C: ConnectionTrait,
{
    let row = entities::repository::Entity::find_by_id(repo_id.to_string())
        .one(conn)
        .await?
        .ok_or_else(|| {
            PostgresError::internal_message("repository row disappeared while reading")
        })?;
    repository_from_model(conn, row).await
}

async fn readable_repo_row<C>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<(RepoReadRow, RepositoryAccess)>, PostgresError>
where
    C: ConnectionTrait,
{
    let Some(row) = repo_read_row_by_owner_name(conn, owner, name).await? else {
        return Ok(None);
    };
    let permissions = member_permissions_for_viewer(conn, &row, viewer_user_id).await?;
    let access = access_for_row(&row, viewer_user_id, permissions)?;
    if !viewer_can_read(conn, &row, &access).await? {
        return Ok(None);
    }
    Ok(Some((row, access)))
}

async fn summary_for_viewer_row<C>(
    conn: &C,
    row: RepoReadRow,
    access: RepositoryAccess,
) -> Result<Option<RepoSummaryRead>, PostgresError>
where
    C: ConnectionTrait,
{
    if !viewer_can_read(conn, &row, &access).await? {
        return Ok(None);
    }
    Ok(Some(summary_from_row(row, access)?))
}

fn summary_from_row(
    row: RepoReadRow,
    access: RepositoryAccess,
) -> Result<RepoSummaryRead, PostgresError> {
    let lifecycle_state = row.publication_state()?;
    let vcs_backend = entities::decode_enum(row.vcs_backend.clone())?;
    let change_version = access.visible_version(row.change_version()?);
    let content_version = access.visible_version(row.content_version()?);
    let views = row.views()?;
    Ok(RepoSummaryRead {
        open_request_count: 0,
        id: row.id,
        owner_handle: row.owner_handle,
        name: row.name,
        description: row.description,
        website_url: row.website_url,
        lifecycle_state,
        vcs_backend,
        change_version,
        content_version,
        views,
        access,
    })
}

fn access_for_row(
    row: &RepoReadRow,
    viewer_user_id: Option<&str>,
    member_permissions: Option<RepositoryMemberPermissions>,
) -> Result<RepositoryAccess, PostgresError> {
    let views = row.views()?;
    let Some(user_id) = viewer_user_id else {
        return Ok(RepositoryAccess::anonymous(&views));
    };
    let publication_state = row.publication_state()?;
    Ok(repository_access_for_user_id(
        &row.owner_user_id,
        publication_state,
        member_permissions,
        user_id,
        &views,
    ))
}

async fn viewer_can_read<C>(
    conn: &C,
    row: &RepoReadRow,
    access: &RepositoryAccess,
) -> Result<bool, PostgresError>
where
    C: ConnectionTrait,
{
    let lifecycle_state = row.publication_state()?;
    let public_files_visible = access.actor == RepositoryActor::Public
        && lifecycle_state == RepoLifecycleState::Ready
        && public_repository_visible(conn, row).await?;
    Ok(can_read_repository(
        lifecycle_state,
        access,
        public_files_visible,
    ))
}

async fn public_repository_visible<C: ConnectionTrait>(
    conn: &C,
    row: &RepoReadRow,
) -> Result<bool, PostgresError> {
    let repo_id = row.id.as_str();
    let content_version = row.content_version()?;
    if row.vcs_backend == "native" {
        let config = super::decode_json(row.repo_config.clone())?;
        return super::native_vcs::public_files_visible(conn, repo_id, &config).await;
    }
    let views = super::projection_read_models::repository_views(conn, repo_id).await?;
    let Some(public_view) = views.anyone() else {
        return Ok(false);
    };
    if let Some(view) = super::projection_read_models::live_projection_read_model(
        conn,
        repo_id,
        content_version,
        public_view,
    )
    .await?
    {
        return Ok(view.visible_files);
    }

    let repo = hydrate_repo_from_row_id(conn, repo_id).await?;
    Ok(has_visible_projected_non_control_files(
        &repo,
        repo.repo_config.views(),
        public_view,
    ))
}

impl RepoReadRow {
    fn views(&self) -> Result<Views, PostgresError> {
        let config: scope_domain::repo_config::RepoConfig =
            super::decode_json(self.repo_config.clone())?;
        Ok(config.views)
    }

    fn publication_state(&self) -> Result<RepoLifecycleState, PostgresError> {
        entities::decode_enum(self.publication_state.clone())
    }

    fn change_version(&self) -> Result<u64, PostgresError> {
        i64_to_u64(self.change_version, "repository change version")
    }

    fn content_version(&self) -> Result<u64, PostgresError> {
        i64_to_u64(self.content_version, "repository content version")
    }
}

#[derive(FromQueryResult)]
struct OpenRequestCount {
    repo_id: String,
    count: i64,
}

async fn load_open_request_counts<C: ConnectionTrait>(
    conn: &C,
    summaries: &mut [RepoSummaryRead],
) -> Result<(), PostgresError> {
    if summaries.is_empty() {
        return Ok(());
    }
    use entities::request::{Column, Entity};
    let visibility = summaries
        .iter()
        .try_fold(Condition::any(), |condition, summary| {
            Ok::<_, PostgresError>(condition.add(
                Condition::all().add(Column::RepoId.eq(&summary.id)).add(
                    super::request_rows::request_list_condition(
                        &scope_domain::requests::request_list_predicate(
                            summary.access.clone(),
                            None,
                            &summary.views,
                        ),
                    )?,
                ),
            ))
        })?;
    let counts = Entity::find()
        .select_only()
        .column(Column::RepoId)
        .column_as(Column::Id.count(), "count")
        .filter(Column::SubmittedAtUnix.is_not_null())
        .filter(Column::ClosedAtUnix.is_null())
        .filter(Column::MergedAtUnix.is_null())
        .filter(visibility)
        .group_by(Column::RepoId)
        .into_model::<OpenRequestCount>()
        .all(conn)
        .await?
        .into_iter()
        .map(|row| (row.repo_id, row.count))
        .collect::<BTreeMap<_, _>>();
    for summary in summaries {
        summary.open_request_count = usize::try_from(*counts.get(&summary.id).unwrap_or(&0))
            .map_err(PostgresError::internal)?;
    }
    Ok(())
}
