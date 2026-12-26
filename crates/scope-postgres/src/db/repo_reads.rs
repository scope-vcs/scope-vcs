use super::{RepositoryStore, begin_metadata_read_snapshot, entities, repository_from_model};
use crate::db::sql::IntColExt;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder,
    QuerySelect,
};
use std::collections::BTreeMap;
use {
    crate::error::PostgresError,
    scope_domain::{
        repo_config::RepoConfig,
        repository::access::{
            RepositoryAccess, RepositoryActor, can_read_repository, repository_access_for_user_id,
        },
        repository::collaboration::RepositoryMemberPermissions,
        repository::{RepoLifecycleState, Repository, VcsBackend, repo_id},
        views::Views,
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
        super::repository_access::repository_views(self.db.as_ref(), repo_id).await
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
}

async fn owner_profile_tx<C: ConnectionTrait>(
    conn: &C,
    handle: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<OwnerProfileRead>, PostgresError> {
    let Some(owner) = entities::user::Entity::find()
        .filter(entities::user::Column::Handle.eq(handle.to_string()))
        .one(conn)
        .await?
    else {
        return Ok(None);
    };

    let rows = repo_read_rows_for_owner(conn, &owner.id).await?;
    let mut repositories = readable_summaries(conn, rows, viewer_user_id).await?;
    repositories.sort_by(|left, right| left.id.cmp(&right.id));

    Ok(Some(OwnerProfileRead {
        handle: owner.handle,
        repositories,
    }))
}

async fn repo_summary_tx<C: ConnectionTrait>(
    conn: &C,
    owner: &str,
    name: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<RepoSummaryRead>, PostgresError> {
    let row = repo_read_row_by_owner_name(conn, owner, name).await?;
    Ok(
        readable_summaries(conn, row.into_iter().collect(), viewer_user_id)
            .await?
            .pop(),
    )
}

async fn readable_summaries<C: ConnectionTrait>(
    conn: &C,
    rows: Vec<RepoReadRow>,
    viewer_user_id: Option<&str>,
) -> Result<Vec<RepoSummaryRead>, PostgresError> {
    let mut member_permissions = member_permissions_for_rows(conn, &rows, viewer_user_id).await?;
    let mut candidates = Vec::new();
    let mut public = Vec::new();
    for row in rows {
        let config: RepoConfig = super::decode_json(row.repo_config.clone())?;
        let views = config.views().clone();
        let permissions = member_permissions.remove(&row.id);
        let access = access_for_row(&row, viewer_user_id, permissions, &views)?;
        let lifecycle_state = row.publication_state()?;
        if access.actor == RepositoryActor::Public && lifecycle_state == RepoLifecycleState::Ready {
            public.push((row.id.clone(), config));
        }
        candidates.push((row, access, views, lifecycle_state));
    }
    let with_public_files =
        super::native_vcs::repositories_with_public_files(conn, &public).await?;
    let mut summaries = Vec::new();
    for (row, access, views, lifecycle_state) in candidates {
        let public_files_visible = with_public_files.contains(&row.id);
        if can_read_repository(lifecycle_state, &access, public_files_visible) {
            summaries.push(summary_from_row(row, access, views)?);
        }
    }
    load_open_request_counts(conn, &mut summaries).await?;
    Ok(summaries)
}

async fn repo_read_row_by_owner_name<C: ConnectionTrait>(
    conn: &C,
    owner: &str,
    name: &str,
) -> Result<Option<RepoReadRow>, PostgresError> {
    let id = repo_id(owner, name);
    repo_read_query()
        .filter(entities::repository::Column::Id.eq(id))
        .into_model::<RepoReadRow>()
        .one(conn)
        .await
        .map_err(PostgresError::from)
}

async fn repo_read_rows_for_owner<C: ConnectionTrait>(
    conn: &C,
    user_id: &str,
) -> Result<Vec<RepoReadRow>, PostgresError> {
    repo_read_query()
        .filter(entities::repository::Column::OwnerUserId.eq(user_id.to_string()))
        .order_by_asc(entities::repository::Column::Id)
        .into_model::<RepoReadRow>()
        .all(conn)
        .await
        .map_err(PostgresError::from)
}

fn repo_read_query() -> sea_orm::Select<entities::repository::Entity> {
    use entities::repository::{Column, Entity};
    Entity::find()
        .select_only()
        .column(Column::Id)
        .column(Column::OwnerHandle)
        .column(Column::Name)
        .column(Column::Description)
        .column(Column::WebsiteUrl)
        .column(Column::OwnerUserId)
        .column(Column::PublicationState)
        .column(Column::VcsBackend)
        .column(Column::ChangeVersion)
        .column(Column::ContentVersion)
        .column(Column::RepoConfig)
}

async fn member_permissions_for_rows<C: ConnectionTrait>(
    conn: &C,
    rows: &[RepoReadRow],
    viewer_user_id: Option<&str>,
) -> Result<BTreeMap<String, RepositoryMemberPermissions>, PostgresError> {
    use entities::repository_member::{Column, Entity};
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
    let members = Entity::find()
        .filter(Column::RepoId.is_in(repo_ids))
        .filter(Column::UserId.eq(user_id.to_string()))
        .all(conn)
        .await?;

    members
        .into_iter()
        .map(|member| {
            Ok((
                member.repo_id.clone(),
                member.try_into_domain()?.permissions,
            ))
        })
        .collect()
}

fn summary_from_row(
    row: RepoReadRow,
    access: RepositoryAccess,
    views: Views,
) -> Result<RepoSummaryRead, PostgresError> {
    let lifecycle_state = row.publication_state()?;
    let vcs_backend = entities::decode_enum(row.vcs_backend.clone())?;
    let change_version = access.visible_version(row.change_version()?);
    let content_version = access.visible_version(row.content_version()?);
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
    views: &Views,
) -> Result<RepositoryAccess, PostgresError> {
    let Some(user_id) = viewer_user_id else {
        return Ok(RepositoryAccess::anonymous(views));
    };
    let publication_state = row.publication_state()?;
    Ok(repository_access_for_user_id(
        &row.owner_user_id,
        publication_state,
        member_permissions,
        user_id,
        views,
    ))
}

impl RepoReadRow {
    fn publication_state(&self) -> Result<RepoLifecycleState, PostgresError> {
        entities::decode_enum(self.publication_state.clone())
    }

    fn change_version(&self) -> Result<u64, PostgresError> {
        self.change_version.to_u64("repository change version")
    }

    fn content_version(&self) -> Result<u64, PostgresError> {
        self.content_version.to_u64("repository content version")
    }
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
        .into_tuple::<(String, i64)>()
        .all(conn)
        .await?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    for summary in summaries {
        summary.open_request_count = usize::try_from(*counts.get(&summary.id).unwrap_or(&0))
            .map_err(PostgresError::internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
