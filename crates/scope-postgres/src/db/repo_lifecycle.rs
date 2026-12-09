use super::{
    GeneratedIdKind, RepositoryStore, acquire_aggregate_lock,
    cleanup_queue::{
        claim::claim_pending_repo_storage_cleanup,
        completion::complete_claimed_repo_storage_cleanup,
        queue::pending_repo_storage_cleanup_exists,
    },
    entities,
    generated_ids::generate_id,
    object_references::delete_repository_object_references,
    repo_effects::save_repo_effects,
    repository_from_model,
    repository_rows::insert_repository,
    request_media::tombstone_repository_attachments,
    request_rows::requests_by_repo_id,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::error::PostgresError;
use scope_domain::{
    repo_actions::{create_repo as create_repo_command, delete_repo as delete_repo_command},
    repository::{Repository, RepositoryIncarnation, repo_id},
    views::ZoneId,
};
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, TransactionTrait};

#[cfg(test)]
use super::MetadataStore;

#[derive(Debug)]
pub enum RepositoryCreationError<E> {
    Cleanup(E),
    Persistence(PostgresError),
}

impl<E> From<PostgresError> for RepositoryCreationError<E> {
    fn from(error: PostgresError) -> Self {
        Self::Persistence(error)
    }
}

pub struct CreateRepositoryCommand {
    pub owner_user_id: String,
    pub name: String,
    pub default_zone: ZoneId,
    pub now_unix: u64,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "create_repo"))]
    pub async fn create_repo<F, E>(
        &self,
        command: CreateRepositoryCommand,
        cleanup_pending_storage: F,
    ) -> Result<Repository, RepositoryCreationError<E>>
    where
        F: FnOnce(&scope_domain::repo_actions::RepoStorageCleanup) -> Result<(), E>
            + Send
            + 'static,
        E: Send + 'static,
    {
        let CreateRepositoryCommand {
            owner_user_id,
            name,
            default_zone,
            now_unix,
        } = command;
        let owner = entities::user::Entity::find_by_id(owner_user_id)
            .one(self.db.as_ref())
            .await
            .map_err(PostgresError::internal)?
            .ok_or_else(|| PostgresError::internal_message("signed-in user was not persisted"))?
            .into_domain();
        let incarnation_id = generate_id(GeneratedIdKind::RepositoryIncarnation)?;
        let repo = create_repo_command(&owner, &name, default_zone, incarnation_id)
            .map_err(PostgresError::from)?;
        let repo_id = repo.record.id.clone();
        self.with_repo_storage_lock(&repo_id, move || async move {
            let claim_tx = self.db.begin().await.map_err(PostgresError::internal)?;
            lock_repository(&claim_tx, &repo.record.id, RepositoryLock::Lifecycle).await?;
            ensure_repository_absent(&claim_tx, &repo.record.id).await?;
            let cleanup_claim =
                claim_pending_repo_storage_cleanup(&claim_tx, &repo.record.id, now_unix).await?;
            claim_tx.commit().await.map_err(PostgresError::internal)?;

            if let Some(claim) = cleanup_claim.as_ref() {
                cleanup_pending_storage(&claim.cleanup)
                    .map_err(RepositoryCreationError::Cleanup)?;
            }

            let tx = self.db.begin().await.map_err(PostgresError::internal)?;
            lock_repository(&tx, &repo.record.id, RepositoryLock::Lifecycle).await?;
            ensure_repository_absent(&tx, &repo.record.id).await?;
            match cleanup_claim {
                Some(claim) => {
                    complete_claimed_repo_storage_cleanup(&tx, &repo.record.id, &claim, now_unix)
                        .await?
                }
                None if pending_repo_storage_cleanup_exists(&tx, &repo.record.id).await? => {
                    return Err(PostgresError::conflict(
                        "repository storage cleanup changed during creation; retry",
                    )
                    .into());
                }
                None => {}
            }

            insert_repository(&tx, &repo).await?;
            tx.commit().await.map_err(PostgresError::internal)?;
            Ok(repo)
        })
        .await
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

pub(super) async fn delete_locked_repository(
    tx: &DatabaseTransaction,
    repo: &Repository,
    user_id: &str,
    owner: &str,
    name: &str,
    now_unix: u64,
) -> Result<String, PostgresError> {
    let repo_id = repo.record.id.clone();
    let mutation = delete_repo_command(repo, user_id, owner, name)?;
    lock_requests_for_repo_postgres(tx, &repo_id).await?;
    tombstone_repository_attachments(tx, &repo_id, now_unix).await?;
    delete_repository_object_references(tx, &repo_id).await?;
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

    save_repo_effects(tx, &mutation.effects, now_unix).await?;
    Ok(mutation.result)
}

async fn ensure_repository_absent<C>(conn: &C, repo_id: &str) -> Result<(), PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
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
