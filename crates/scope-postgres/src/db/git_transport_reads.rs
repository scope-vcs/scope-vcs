use super::{
    RepositoryStore, begin_metadata_read_snapshot,
    repository_access::{RepositoryAccessRead, load_access, load_repo_record, repository_views},
};
use crate::error::PostgresError;
use scope_domain::{
    repository::{RepoRecord, RepositoryIncarnation, access::RepositoryAccessContext, repo_id},
    views::Views,
};
use sea_orm::ConnectionTrait;

#[derive(Clone, Debug)]
pub struct GitReadSource {
    pub context: RepositoryAccessContext,
    pub public_files_visible: bool,
    pub repo_config: scope_domain::repo_config::RepoConfig,
}

impl GitReadSource {
    fn new(read: RepositoryAccessRead, public_files_visible: bool) -> Self {
        Self {
            context: read.context,
            public_files_visible,
            repo_config: read.repo_config,
        }
    }
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_read_source"))]
    pub async fn git_read_source(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<GitReadSource>, PostgresError> {
        let id = repo_id(owner, name);
        if viewer_user_id.is_some() {
            let read = load_access(self.db.as_ref(), &id, viewer_user_id).await?;
            if !read.as_ref().is_some_and(|read| read.depends_on_files()) {
                return Ok(read.map(|read| GitReadSource::new(read, false)));
            }
        }
        let Some((tx, read, public_files_visible)) =
            self.begin_access_snapshot(&id, viewer_user_id).await?
        else {
            return Ok(None);
        };
        tx.commit().await?;
        Ok(Some(GitReadSource::new(read, public_files_visible)))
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
