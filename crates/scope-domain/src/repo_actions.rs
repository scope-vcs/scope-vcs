use super::{
    account::UserAccount,
    repository::{CatalogError, Repository},
    views::ZoneId,
};
use crate::error::DomainError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoStorageCleanup {
    pub owner_handle: String,
    pub repo_name: String,
    pub incarnation: crate::repository::RepositoryIncarnation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoEffect {
    DeleteRepoStorage(RepoStorageCleanup),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoMutation<T> {
    pub result: T,
    pub effects: Vec<RepoEffect>,
}

impl<T> RepoMutation<T> {
    fn new(result: T, effects: Vec<RepoEffect>) -> Self {
        Self { result, effects }
    }
}

pub(crate) fn ensure_repo_owner(repo: &Repository, user_id: &str) -> Result<(), DomainError> {
    if !repo.is_owner_user(user_id) {
        return Err(DomainError::forbidden("owner role required"));
    }
    Ok(())
}

pub(crate) fn ensure_repo_delete_owner(
    repo: &Repository,
    user_id: &str,
    owner: &str,
    name: &str,
) -> Result<(), DomainError> {
    match ensure_repo_owner(repo, user_id) {
        Ok(()) => Ok(()),
        Err(_) => Err(hidden_repo_not_found(owner, name)),
    }
}

pub fn hidden_repo_not_found(owner: &str, name: &str) -> DomainError {
    DomainError::not_found(format!("repo {owner}/{name} not found"))
}

pub(crate) fn catalog_error(error: CatalogError) -> DomainError {
    match error {
        CatalogError::InvalidRepositoryName(message)
        | CatalogError::InvalidRepositoryIdentity(message) => DomainError::invalid_input(message),
        CatalogError::UnknownZone(zone) => {
            DomainError::invalid_input(format!("unknown zone {zone}"))
        }
    }
}

pub fn create_repo(
    owner: &UserAccount,
    name: &str,
    default_zone: ZoneId,
    incarnation_id: impl Into<String>,
) -> Result<Repository, DomainError> {
    Repository::new(owner, name, default_zone, incarnation_id).map_err(catalog_error)
}

pub fn delete_repo(
    repo: &Repository,
    user_id: &str,
    owner: &str,
    name: &str,
) -> Result<RepoMutation<String>, DomainError> {
    ensure_repo_delete_owner(repo, user_id, owner, name)?;
    let effects = vec![RepoEffect::DeleteRepoStorage(RepoStorageCleanup {
        owner_handle: owner.to_string(),
        repo_name: name.to_string(),
        incarnation: repo.incarnation(),
    })];
    Ok(RepoMutation::new(repo.record.id.clone(), effects))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_repo_returns_storage_cleanup_effect() {
        let owner = UserAccount {
            id: "owner-id".to_string(),
            handle: "owner".to_string(),
            email: "owner@example.com".to_string(),
            email_verified: true,
        };
        let repo = Repository::new(&owner, "repo", ZoneId::private(), "repoi_test").unwrap();

        let mutation = delete_repo(&repo, &owner.id, &owner.handle, &repo.record.name).unwrap();

        assert_eq!(mutation.result, repo.record.id);
        assert_eq!(
            mutation.effects,
            vec![RepoEffect::DeleteRepoStorage(RepoStorageCleanup {
                owner_handle: owner.handle,
                repo_name: "repo".to_string(),
                incarnation: repo.incarnation(),
            })]
        );
    }
}
