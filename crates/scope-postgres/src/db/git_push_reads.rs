use super::sql::{joined_member_permissions, repo_columns};
use super::{RepositoryStore, entities};
use crate::db::sql::IntColExt;
use crate::db::sql::PgConnExt;
use sea_orm::{ConnectionTrait, FromQueryResult, QueryResult};
use std::sync::OnceLock;
use {
    crate::error::PostgresError,
    scope_domain::{
        repo_config::RepoConfig,
        repository::access::{RepositoryAccess, repository_access_for_user_id},
        repository::{RepoLifecycleState, RepositoryIncarnation, VcsBackend, repo_id},
    },
};

#[derive(Clone, Debug)]
pub struct GitPushState {
    pub repo_id: String,
    pub incarnation: RepositoryIncarnation,
    pub owner_user_id: String,
    pub lifecycle_state: RepoLifecycleState,
    pub vcs_backend: VcsBackend,
    pub access: RepositoryAccess,
    pub repo_config: RepoConfig,
    pub change_version: u64,
    pub content_version: u64,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_push_state"))]
    pub async fn git_push_state(
        &self,
        owner: &str,
        name: &str,
        user_id: &str,
    ) -> Result<Option<GitPushState>, PostgresError> {
        let id = repo_id(owner, name);
        git_push_state_for_id(self.db.as_ref(), &id, user_id).await
    }
}

pub(super) async fn git_push_state_for_id<C: ConnectionTrait>(
    conn: &C,
    id: &str,
    user_id: &str,
) -> Result<Option<GitPushState>, PostgresError> {
    conn.pg_one(git_push_state_sql(), [id.into(), user_id.into()])
        .await?
        .map(|row| git_push_state_from_row(&row, id, user_id))
        .transpose()
}

fn git_push_state_from_row(
    row: &QueryResult,
    id: &str,
    user_id: &str,
) -> Result<GitPushState, PostgresError> {
    let repo_row = PushRepositoryRow::from_query_result(row, "r_")?;
    let permissions = joined_member_permissions(row)?;
    let lifecycle_state = entities::decode_enum(repo_row.publication_state)?;
    let vcs_backend = entities::decode_enum(repo_row.vcs_backend)?;
    let repo_config: RepoConfig =
        serde_json::from_value(repo_row.repo_config).map_err(PostgresError::internal)?;
    let access = repository_access_for_user_id(
        &repo_row.owner_user_id,
        lifecycle_state,
        permissions,
        user_id,
        repo_config.views(),
    );
    Ok(GitPushState {
        incarnation: RepositoryIncarnation::new(id, repo_row.incarnation_id)
            .map_err(PostgresError::internal)?,
        repo_id: id.to_string(),
        owner_user_id: repo_row.owner_user_id,
        lifecycle_state,
        vcs_backend,
        access,
        repo_config,
        change_version: repo_row
            .change_version
            .to_u64("repository change version")?,
        content_version: repo_row
            .content_version
            .to_u64("repository content version")?,
    })
}

#[derive(FromQueryResult)]
struct PushRepositoryRow {
    incarnation_id: String,
    owner_user_id: String,
    publication_state: String,
    vcs_backend: String,
    change_version: i64,
    content_version: i64,
    repo_config: serde_json::Value,
}

fn git_push_state_columns() -> String {
    use entities::repository::Column;
    repo_columns(&[
        Column::IncarnationId,
        Column::OwnerUserId,
        Column::PublicationState,
        Column::VcsBackend,
        Column::ChangeVersion,
        Column::ContentVersion,
        Column::RepoConfig,
    ])
}

const GIT_PUSH_STATE_FROM: &str = "FROM scope_repositories repo
     LEFT JOIN scope_repository_members member
       ON member.repo_id = repo.id AND member.user_id = $2
     WHERE repo.id = $1";

fn git_push_state_sql() -> &'static str {
    static SQL: OnceLock<String> = OnceLock::new();
    SQL.get_or_init(|| format!("SELECT {} {GIT_PUSH_STATE_FROM}", git_push_state_columns()))
}
