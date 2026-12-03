use super::{
    RepositoryStore, entities, integer_columns::u64_to_i64, repository_access::repository_access,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::error::PostgresError;
use scope_domain::{
    repo_metadata::update_repo_metadata,
    repository::{RepoRecord, repo_id},
};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, TransactionTrait};

pub struct RepositoryMetadataUpdate {
    pub record: RepoRecord,
    pub changed: bool,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "update_repository_metadata"))]
    pub async fn update_repository_metadata(
        &self,
        owner: &str,
        name: &str,
        user_id: &str,
        description: Option<String>,
        website_url: Option<String>,
    ) -> Result<RepositoryMetadataUpdate, PostgresError> {
        let repo_id = repo_id(owner, name);
        let tx = self.db.begin().await?;
        lock_repository(&tx, &repo_id, RepositoryLock::Lifecycle).await?;
        let mut repository = repository_access(&tx, &repo_id, Some(user_id))
            .await?
            .ok_or_else(|| PostgresError::not_found(format!("repo {owner}/{name} not found")))?;
        let changed = update_repo_metadata(&mut repository, description, website_url)?;
        if changed {
            let record = &repository.record;
            entities::repository::ActiveModel {
                id: Set(repo_id),
                description: Set(record.description.clone()),
                website_url: Set(record.website_url.clone()),
                change_version: Set(u64_to_i64(
                    record.change_version,
                    "repository change version",
                )?),
                ..Default::default()
            }
            .update(&tx)
            .await?;
        }
        tx.commit().await?;
        Ok(RepositoryMetadataUpdate {
            record: repository.record,
            changed,
        })
    }
}
