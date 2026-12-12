macro_rules! response_enum {
    ($response:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Debug, Serialize)]
        #[serde(rename_all = "snake_case")]
        #[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
        #[cfg_attr(feature = "type-export", ts(rename_all = "snake_case"))]
        pub(crate) enum $response {
            $($variant),+
        }
    };
    ($response:ident => $domain:ident { $($variant:ident),+ $(,)? }) => {
        response_enum!($response { $($variant),+ });

        impl From<$domain> for $response {
            fn from(value: $domain) -> Self {
                match value {
                    $($domain::$variant => Self::$variant),+
                }
            }
        }
    };
}

macro_rules! api_structs {
    ($($derive:ident $name:ident {
        $($(#[$field_meta:meta])* $field:ident: $type:ty),* $(,)?
    })*) => {$(
        #[derive(Debug, serde::$derive)]
        #[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
        pub(crate) struct $name {
            $($(#[$field_meta])* pub(crate) $field: $type,)*
        }
    )*};
}

mod github;
mod repo_collaboration;
mod requests;

pub(crate) use github::*;
pub(crate) use repo_collaboration::*;
pub(crate) use requests::*;
#[cfg(feature = "type-export")]
pub(crate) use scope_api_contract::CommitFileResponse;
use scope_api_contract::{
    DeviceLoginStatus, FileChangeKind, GitOid, RepoInitResponse, RepoSummaryResponse,
    RepositoryAccessResponse, RequestActorSummaryResponse, UserResponse, ViewId, ZoneId,
};
pub(crate) use scope_api_contract::{HistoryEntryKind, ViewsTransition};

use crate::{error::ApiError, languages::language_breakdown};
use scope_domain::{
    account::UserAccount,
    policy::ScopePath,
    repository::RepoRecord,
    repository::access::{RepositoryAccess, can_read_repository},
    repository::repo_relative_scope_path,
    views::Views,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) fn request_actor_summary_response(
    user_id: &str,
    users: &BTreeMap<String, UserAccount>,
) -> Result<RequestActorSummaryResponse, ApiError> {
    let user = users
        .get(user_id)
        .ok_or_else(|| ApiError::internal_message("request actor was not persisted"))?;
    Ok(RequestActorSummaryResponse {
        id: user.id.clone(),
        handle: user.handle.clone(),
    })
}

pub(crate) fn github_account_response(
    account: &scope_domain::github::account::GitHubAccount,
) -> scope_api_contract::GitHubAccountResponse {
    scope_api_contract::GitHubAccountResponse {
        github_user_id: account.id,
        login: account.login.clone(),
        account_type: account.account_type.into(),
        avatar_url: account.avatar_url.clone(),
    }
}

pub(crate) fn recorded_actor_response(
    user_id: Option<&str>,
    users: &BTreeMap<String, UserAccount>,
) -> Result<Option<RequestActorSummaryResponse>, ApiError> {
    user_id
        .map(|user_id| request_actor_summary_response(user_id, users))
        .transpose()
}

#[derive(Debug, Serialize)]
pub(crate) struct HealthResponse {
    pub(crate) status: &'static str,
    pub(crate) service: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReadinessResponse {
    pub(crate) status: &'static str,
    pub(crate) service: &'static str,
    pub(crate) checks: Vec<ReadinessCheckResponse>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReadinessCheckResponse {
    pub(crate) name: &'static str,
    pub(crate) status: &'static str,
}

pub(crate) fn user_response(user: UserAccount) -> UserResponse {
    UserResponse {
        id: user.id,
        handle: user.handle,
        email: user.email,
        email_verified: user.email_verified,
    }
}

pub(crate) fn git_oid_response(value: String) -> Result<GitOid, ApiError> {
    GitOid::try_from(value)
        .map_err(|error| ApiError::internal_message(format!("persisted {error}")))
}

api_structs! {
    Serialize DeviceLoginCompleteResponse { status: DeviceLoginStatus }
    Serialize BrowserLoginCompleteResponse { callback_url: String }
    Serialize CliExchangeGrantResponse { exchange_token: String, expires_at_unix: u64 }
    Serialize CliSessionsResponse { sessions: Vec<CliSessionResponse> }
    Serialize CliSessionResponse {
        id: String,
        label: String,
        created_at_unix: u64,
        last_used_at_unix: Option<u64>,
        expires_at_unix: u64,
    }
    Serialize DeleteRepoResponse { id: String, deleted: bool }
    Deserialize HistoryPageRequest {
        feed: Option<HistoryFeed>,
        view: Option<ViewId>,
        before: Option<String>,
        search: Option<String>,
    }
    Deserialize HistoryEntryRequest { view: Option<ViewId> }
    Deserialize HistoryEntryFileDiffRequest {
        commit_oid: Option<String>,
        visibility_change: Option<String>,
        view: Option<ViewId>,
        path: String,
        format: Option<ReviewFileDiffFormat>,
    }
    Deserialize RequestFileDiffRequest { path: String, format: Option<ReviewFileDiffFormat> }
    Deserialize RepoFileContentRequest {
        path: String,
        view: Option<ViewId>,
        request: Option<String>,
        update: Option<String>,
    }
    Deserialize RepoFilesRequest {
        view: Option<ViewId>,
        request: Option<String>,
        update: Option<String>,
    }
    Deserialize RepoLanguagesRequest { view: Option<ViewId> }
    Serialize HistoryPageResponse {
        feed: HistoryFeed,
        view: ViewId,
        repo_id: String,
        generation: String,
        head_oid: Option<String>,
        entries: Vec<HistoryEntrySummaryResponse>,
        next_cursor: Option<String>,
    }
    Serialize HistoryEntrySummaryResponse {
        occurred_at_unix: Option<i64>,
        id: String,
        source_id: String,
        parent_id: Option<String>,
        kind: HistoryEntryKind,
        author: Option<String>,
        message: String,
        file_change_count: usize,
        visibility_summary: HistoryVisibilitySummaryResponse,
        views: Option<ViewsTransition>,
    }
    Serialize HistoryEntryDetailResponse {
        native_commits: Option<HistoryNativeCommitsResponse>,
        view: ViewId,
        repo_id: String,
        occurred_at_unix: Option<i64>,
        id: String,
        source_id: String,
        older_source_id: Option<String>,
        newer_source_id: Option<String>,
        kind: HistoryEntryKind,
        author: Option<String>,
        message: String,
        file_change_count: usize,
        visibility_summary: HistoryVisibilitySummaryResponse,
        files: Vec<HistoryEntryFileResponse>,
        visibility_changes: Vec<HistoryVisibilityChangeResponse>,
        views: Option<ViewsTransition>,
    }
    Serialize HistoryNativeCommitsResponse {
        view: ViewId,
        commits: Vec<NativeHistoryCommitResponse>,
    }
    Serialize NativeHistoryCommitResponse {
        oid: String,
        parent_oids: Vec<String>,
        tree_oid: String,
        author: String,
        message: String,
        occurred_at_unix: i64,
        files: Vec<HistoryEntryFileResponse>,
    }
    Serialize HistoryVisibilitySummaryResponse { entered_count: usize, left_count: usize }
    Serialize HistoryVisibilityChangeResponse {
        id: String,
        file: Option<HistoryEntryFileResponse>,
        path: String,
        old_label: ZoneId,
        new_label: ZoneId,
    }
    Serialize HistoryEntryFileResponse {
        path: String,
        kind: FileChangeKind,
        old_mode: Option<String>,
        new_mode: Option<String>,
        old_oid: Option<String>,
        new_oid: Option<String>,
        label: ZoneId,
    }
    Serialize RepoFileResponse { path: String, oid: String, tracked: bool, label: ZoneId }
    Serialize RepoLanguageResponse { name: String, color: String, bytes: u64 }
    Serialize RepoFileContentResponse {
        path: String,
        oid: String,
        label: ZoneId,
        size_bytes: u64,
        content: ReviewFileContentResponse,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "type-export", ts(rename_all = "snake_case"))]
pub(crate) enum HistoryFeed {
    #[default]
    Updates,
    All,
    Visibility,
}

pub(crate) use scope_api_contract::{
    ReviewFileContentResponse, ReviewFileDiffFormat, ReviewFileDiffResponse,
    ReviewFilePatchResponse, ReviewTextMetricsResponse,
};

pub(crate) fn repo_summary_for_access(
    record: &RepoRecord,
    access: RepositoryAccess,
    views: &Views,
    open_request_count: usize,
    git_origin: &str,
) -> Option<RepoSummaryResponse> {
    if !access.is_maintainer() || !can_read_repository(record.lifecycle_state, &access, false) {
        return None;
    }

    let scope_api_contract::Views {
        zones,
        views: definitions,
    } = views.into();
    Some(RepoSummaryResponse {
        id: record.id.clone(),
        owner_handle: record.owner_handle.clone(),
        name: record.name.clone(),
        description: record.description.clone(),
        website_url: record.website_url.clone(),
        git_remote_url: repository_git_remote_url(
            git_origin,
            access.reader_view().unwrap_or_else(|| views.full()),
            &record.owner_handle,
            &record.name,
        ),
        lifecycle_state: record.lifecycle_state.into(),
        vcs_backend: record.vcs_backend.into(),
        change_version: access.visible_version(record.change_version),
        content_version: access.visible_version(record.content_version),
        access: repository_access_response(access),
        zones,
        views: definitions,
        open_request_count,
    })
}

pub(crate) fn repository_access_response(access: RepositoryAccess) -> RepositoryAccessResponse {
    RepositoryAccessResponse {
        actor: access.actor.into(),
        view: access.view.clone().map(Into::into),
        can_push: access.can_push,
        can_change_file_visibility: access.can_change_file_visibility,
        can_manage_members: access.can_manage_members,
        can_delete_repo: access.can_delete_repo,
    }
}

pub(crate) fn repo_init_response(repo_summary: RepoSummaryResponse) -> RepoInitResponse {
    RepoInitResponse {
        git_remote_url: repo_summary.git_remote_url.clone(),
        remote_name: "scope".to_string(),
        push_branch: "main".to_string(),
        repo: repo_summary,
    }
}

pub(crate) fn repository_git_remote_url(
    git_origin: &str,
    view: &scope_domain::views::ViewId,
    owner: &str,
    repo: &str,
) -> String {
    format!(
        "{}{}",
        git_origin.trim_end_matches('/'),
        scope_api_contract::routes::git_repo(view.as_str(), owner, repo)
    )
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
    repo_relative_scope_path(path).map_err(ApiError::bad_request)
}
