use crate::error::ApiError;
use crate::languages::language_breakdown;
use scope_api_contract::ZoneId;
use scope_domain::{
    policy::ScopePath, projection_views::repo_scope_path as domain_repo_scope_path,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoFileResponse {
    pub(crate) path: String,
    pub(crate) oid: String,
    pub(crate) tracked: bool,
    pub(crate) label: ZoneId,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoLanguageResponse {
    pub(crate) name: String,
    pub(crate) color: String,
    pub(crate) bytes: u64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoFileContentResponse {
    pub(crate) path: String,
    pub(crate) oid: String,
    pub(crate) label: ZoneId,
    pub(crate) size_bytes: u64,
    pub(crate) content: super::ReviewFileContentResponse,
}

pub(crate) fn language_responses(file_sizes: &[(String, u64)]) -> Vec<RepoLanguageResponse> {
    language_breakdown(
        file_sizes
            .iter()
            .map(|(path, bytes)| (path.as_str(), *bytes)),
    )
    .into_iter()
    .map(|share| RepoLanguageResponse {
        name: share.name.to_string(),
        color: share.color.to_string(),
        bytes: share.bytes,
    })
    .collect()
}

pub(crate) fn repo_scope_path(path: &str) -> Result<ScopePath, ApiError> {
    Ok(domain_repo_scope_path(path)?)
}
