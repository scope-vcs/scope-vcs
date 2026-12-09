use super::{
    content::SourceBlob, policy::ScopePath, repository::repo_relative_scope_path, views::ZoneId,
};
use crate::error::DomainError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionViewFile {
    pub path: ScopePath,
    pub oid: String,
    pub tracked: bool,
    pub label: ZoneId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionViewFileContent {
    pub file: ProjectionViewFile,
    pub blob: SourceBlob,
}

pub fn repo_scope_path(path: &str) -> Result<ScopePath, DomainError> {
    repo_relative_scope_path(path).map_err(DomainError::invalid_input)
}
