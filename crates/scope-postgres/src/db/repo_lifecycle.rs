use super::{
    GeneratedIdKind, RepositoryStore, acquire_aggregate_lock, entities, generated_ids::generate_id,
    repository_access::repository_access, repository_from_model,
    repository_rows::insert_repository, request_media::tombstone_repository_attachments,
    request_rows::requests_by_repo_id,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::sql::IntColExt;
use crate::error::PostgresError;
use scope_domain::{
    repo_actions::{create_repo as create_repo_command, delete_repo as delete_repo_command},
    repo_metadata::update_repo_metadata,
    repository::{RepoRecord, Repository, RepositoryIncarnation, repo_id},
    views::{Views, ZoneId},
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    TransactionTrait,
};

#[cfg(test)]
use super::MetadataStore;

pub struct CreateRepositoryCommand {
    pub owner_user_id: String,
    pub name: String,
    pub default_zone: ZoneId,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "create_repo"))]
    pub async fn create_repo(
        &self,
        command: CreateRepositoryCommand,
    ) -> Result<Repository, PostgresError> {
        let tx = self.db.begin().await?;
        let repo = create_repository(&tx, command, false).await?;
        tx.commit().await?;
        Ok(repo)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "delete_repo"))]
    pub async fn delete_repo(
        &self,
        owner: &str,
        name: &str,
        expected_incarnation: &RepositoryIncarnation,
        user_id: &str,
        now_unix: u64,
    ) -> Result<String, PostgresError> {
        let repo_id = repo_id(owner, name);
        let tx = self.db.begin().await?;
        lock_repository(&tx, &repo_id, RepositoryLock::Lifecycle).await?;
        let repo = entities::repository::Entity::find_by_id(repo_id.clone())
            .one(&tx)
            .await?
            .ok_or_else(|| scope_domain::repo_actions::hidden_repo_not_found(owner, name))?;
        let repo = repository_from_model(&tx, repo).await?;
        if &repo.incarnation() != expected_incarnation {
            return Err(PostgresError::conflict(
                "repository changed during deletion; retry",
            ));
        }
        let deleted = delete_locked_repository(&tx, &repo, user_id, owner, name, now_unix).await?;
        tx.commit().await?;
        Ok(deleted)
    }
}

pub(super) async fn create_repository(
    tx: &DatabaseTransaction,
    command: CreateRepositoryCommand,
    team_view: bool,
) -> Result<Repository, PostgresError> {
    let CreateRepositoryCommand {
        owner_user_id,
        name,
        default_zone,
    } = command;
    let owner = entities::user::Entity::find_by_id(owner_user_id)
        .one(tx)
        .await?
        .ok_or_else(|| PostgresError::internal_message("signed-in user was not persisted"))?
        .into_domain();
    let incarnation_id = generate_id(GeneratedIdKind::RepositoryIncarnation)?;
    let mut repo = create_repo_command(&owner, &name, default_zone, incarnation_id)?;
    if team_view {
        repo.repo_config.views = Views::with_team()?;
    }
    lock_repository(tx, &repo.record.id, RepositoryLock::Lifecycle).await?;
    ensure_repository_absent(tx, &repo.record.id).await?;
    insert_repository(tx, &repo).await?;
    Ok(repo)
}

pub(super) async fn delete_locked_repository(
    tx: &DatabaseTransaction,
    repo: &Repository,
    user_id: &str,
    owner: &str,
    name: &str,
    now_unix: u64,
) -> Result<String, PostgresError> {
    let repo_id = repo.record.id.clone();
    delete_repo_command(repo, user_id, owner, name)?;
    lock_requests_for_repo_postgres(tx, &repo_id).await?;
    tombstone_repository_attachments(tx, &repo_id, now_unix).await?;
    entities::repository_invite::Entity::delete_many()
        .filter(entities::repository_invite::Column::RepoId.eq(repo_id.clone()))
        .exec(tx)
        .await?;
    entities::repository_member::Entity::delete_many()
        .filter(entities::repository_member::Column::RepoId.eq(repo_id.clone()))
        .exec(tx)
        .await?;
    super::github::pushes::queue_github_branch_deletions_for_repository(tx, &repo_id, now_unix)
        .await?;
    entities::repository::Entity::delete_by_id(repo_id.clone())
        .exec(tx)
        .await?;
    Ok(repo_id)
}

async fn ensure_repository_absent<C: sea_orm::ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError> {
    if entities::repository::Entity::find_by_id(repo_id.to_string())
        .one(conn)
        .await?
        .is_some()
    {
        Err(PostgresError::conflict(format!(
            "repo {repo_id} already exists"
        )))
    } else {
        Ok(())
    }
}

async fn lock_requests_for_repo_postgres(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
) -> Result<(), PostgresError> {
    let mut request_ids = requests_by_repo_id(conn, repo_id)
        .await?
        .into_iter()
        .map(|request| request.id)
        .collect::<Vec<_>>();
    request_ids.sort();

    for request_id in request_ids {
        acquire_aggregate_lock(conn, "request", &request_id).await?;
    }
    Ok(())
}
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
                change_version: Set(record.change_version.to_i64("repository change version")?),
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

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::account::UserAccount;

    #[tokio::test]
    async fn stale_delete_cannot_remove_a_recreated_repository() {
        let target = super::super::TestDatabaseTarget::required().unwrap();
        let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
        let owner = UserAccount {
            id: "user_owner".to_string(),
            handle: "owner".to_string(),
            email: "owner@example.com".to_string(),
            email_verified: true,
        };
        let mut catalog = crate::db::CatalogFixture::default();
        let recreated = catalog
            .create_repository(&owner, "repo", ZoneId::parse("private").unwrap())
            .unwrap()
            .clone();
        catalog.users.insert(owner.id.clone(), owner);
        store.admin().seed_catalog_for_tests(catalog).unwrap();
        let predecessor =
            scope_domain::repository::RepositoryIncarnation::new("owner/repo", "repoi_predecessor")
                .unwrap();

        let error = store
            .repositories()
            .delete_repo("owner", "repo", &predecessor, "user_owner", 1_700_000_001)
            .await
            .unwrap_err();

        assert!(error.message.contains("changed during deletion"));
        let persisted = store
            .repositories()
            .repository("owner", "repo")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted.incarnation(), recreated.incarnation());
    }
}
