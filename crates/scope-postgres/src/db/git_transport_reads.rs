use super::{
    RepositoryStore, begin_metadata_read_snapshot, entities,
    projection_read_models::repository_views, repository_access::load_repo_record,
};
use crate::error::PostgresError;
use scope_domain::{
    repository::{RepoRecord, RepositoryIncarnation, access::RepositoryAccessContext, repo_id},
    views::Views,
};
use sea_orm::{ConnectionTrait, EntityTrait, QuerySelect};

#[derive(Clone, Debug)]
pub struct GitReadSource {
    pub context: RepositoryAccessContext,
    pub public_files_visible: bool,
    pub repo_config: scope_domain::repo_config::RepoConfig,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_read_source"))]
    pub async fn git_read_source(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<GitReadSource>, PostgresError> {
        let Some((tx, context, public_files_visible)) = self
            .begin_access_snapshot(&repo_id(owner, name), viewer_user_id)
            .await?
        else {
            return Ok(None);
        };
        let config = entities::repository::Entity::find_by_id(&context.record.id)
            .select_only()
            .column(entities::repository::Column::RepoConfig)
            .into_tuple::<serde_json::Value>()
            .one(&tx)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let repo_config = super::json::decode_json(config)?;
        tx.commit().await?;
        Ok(Some(GitReadSource {
            repo_config,
            context,
            public_files_visible,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_views"))]
    pub async fn repository_views(
        &self,
        incarnation: &RepositoryIncarnation,
        content_version: u64,
    ) -> Result<Views, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let record = load_record_at_version(&tx, incarnation, content_version).await?;
        let views = repository_views(&tx, &record.id).await?;
        tx.commit().await?;
        Ok(views)
    }
}

async fn load_record_at_version<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    content_version: u64,
) -> Result<RepoRecord, PostgresError> {
    let record = load_repo_record(conn, incarnation.repository_id())
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    if record.incarnation() != *incarnation || record.content_version != content_version {
        return Err(PostgresError::conflict(
            "repository content changed while reading its history; retry",
        ));
    }
    Ok(record)
}
