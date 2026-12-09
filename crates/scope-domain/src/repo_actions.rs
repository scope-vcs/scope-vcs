use super::{
    account::UserAccount,
    repository::{CatalogError, Repository},
    views::ZoneId,
};
use crate::error::DomainError;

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
) -> Result<(), DomainError> {
    ensure_repo_delete_owner(repo, user_id, owner, name)
}
