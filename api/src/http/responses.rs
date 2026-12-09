mod github;
mod projections;
mod repo_collaboration;
mod requests;

pub(crate) use github::*;
pub(crate) use projections::*;
pub(crate) use repo_collaboration::*;
pub(crate) use requests::*;
#[cfg(feature = "type-export")]
pub(crate) use scope_api_contract::CommitFileResponse;
use scope_api_contract::{
    DeviceLoginStatus, FileChangeKind, FirstPushTokenResponse, GitOid, GitPushTokenResponse,
    RepoInitResponse, RepoSummaryResponse, RepositoryAccessResponse, RequestActorSummaryResponse,
    UserResponse, ViewId, ZoneId,
};
pub(crate) use scope_api_contract::{HistoryEntryKind, ViewsTransition};

use crate::error::ApiError;
use scope_domain::{
    account::UserAccount,
    repository::access::{RepositoryAccess, can_read_repository},
    repository::credentials::{FirstPushToken, GitPushToken},
    repository::{RepoRecord, Repository},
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

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct DeviceLoginCompleteResponse {
    pub(crate) status: DeviceLoginStatus,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct BrowserLoginCompleteResponse {
    pub(crate) callback_url: String,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct CliExchangeGrantResponse {
    pub(crate) exchange_token: String,
    pub(crate) expires_at_unix: u64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct CliSessionsResponse {
    pub(crate) sessions: Vec<CliSessionResponse>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct CliSessionResponse {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) created_at_unix: u64,
    pub(crate) last_used_at_unix: Option<u64>,
    pub(crate) expires_at_unix: u64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct DeleteRepoResponse {
    pub(crate) id: String,
    pub(crate) deleted: bool,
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

impl From<HistoryFeed> for scope_domain::history::HistoryFeed {
    fn from(feed: HistoryFeed) -> Self {
        match feed {
            HistoryFeed::Updates => Self::Updates,
            HistoryFeed::All => Self::All,
            HistoryFeed::Visibility => Self::Visibility,
        }
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryPageRequest {
    pub(crate) feed: Option<HistoryFeed>,
    pub(crate) view: Option<ViewId>,
    pub(crate) before: Option<String>,
    pub(crate) search: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryEntryRequest {
    pub(crate) view: Option<ViewId>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryEntryFileDiffRequest {
    pub(crate) commit_oid: Option<String>,
    pub(crate) visibility_change: Option<String>,
    pub(crate) view: Option<ViewId>,
    pub(crate) path: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RequestFileDiffRequest {
    pub(crate) path: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoFileContentRequest {
    pub(crate) path: String,
    pub(crate) view: Option<ViewId>,
    pub(crate) request: Option<String>,
    pub(crate) update: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoFilesRequest {
    pub(crate) view: Option<ViewId>,
    pub(crate) request: Option<String>,
    pub(crate) update: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct RepoLanguagesRequest {
    pub(crate) view: Option<ViewId>,
}

pub(crate) use scope_api_contract::{ReviewFileContentResponse, ReviewFileDiffResponse};

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryPageResponse {
    pub(crate) feed: HistoryFeed,
    pub(crate) view: ViewId,
    pub(crate) repo_id: String,
    pub(crate) generation: String,
    pub(crate) head_oid: Option<String>,
    pub(crate) entries: Vec<HistoryEntrySummaryResponse>,
    pub(crate) next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryEntrySummaryResponse {
    pub(crate) occurred_at_unix: Option<i64>,
    pub(crate) id: String,
    pub(crate) source_id: String,
    pub(crate) parent_id: Option<String>,
    pub(crate) kind: HistoryEntryKind,
    pub(crate) author: Option<String>,
    pub(crate) message: String,
    pub(crate) file_change_count: usize,
    pub(crate) visibility_summary: HistoryVisibilitySummaryResponse,
    pub(crate) views: Option<ViewsTransition>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryEntryDetailResponse {
    pub(crate) native_commits: Option<HistoryNativeCommitsResponse>,
    pub(crate) view: ViewId,
    pub(crate) repo_id: String,
    pub(crate) occurred_at_unix: Option<i64>,
    pub(crate) id: String,
    pub(crate) source_id: String,
    pub(crate) older_source_id: Option<String>,
    pub(crate) newer_source_id: Option<String>,
    pub(crate) kind: HistoryEntryKind,
    pub(crate) author: Option<String>,
    pub(crate) message: String,
    pub(crate) file_change_count: usize,
    pub(crate) visibility_summary: HistoryVisibilitySummaryResponse,
    pub(crate) files: Vec<HistoryEntryFileResponse>,
    pub(crate) visibility_changes: Vec<HistoryVisibilityChangeResponse>,
    pub(crate) views: Option<ViewsTransition>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryNativeCommitsResponse {
    pub(crate) view: ViewId,
    pub(crate) commits: Vec<NativeHistoryCommitResponse>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct NativeHistoryCommitResponse {
    pub(crate) oid: String,
    pub(crate) parent_oids: Vec<String>,
    pub(crate) tree_oid: String,
    pub(crate) author: String,
    pub(crate) message: String,
    pub(crate) occurred_at_unix: i64,
    pub(crate) files: Vec<HistoryEntryFileResponse>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryVisibilitySummaryResponse {
    pub(crate) entered_count: usize,
    pub(crate) left_count: usize,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryVisibilityChangeResponse {
    pub(crate) id: String,
    pub(crate) file: Option<HistoryEntryFileResponse>,
    pub(crate) path: String,
    pub(crate) old_label: ZoneId,
    pub(crate) new_label: ZoneId,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct HistoryEntryFileResponse {
    pub(crate) path: String,
    pub(crate) kind: FileChangeKind,
    pub(crate) old_mode: Option<String>,
    pub(crate) new_mode: Option<String>,
    pub(crate) old_oid: Option<String>,
    pub(crate) new_oid: Option<String>,
    pub(crate) label: ZoneId,
}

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

pub(crate) fn repo_init_response(
    repo: &Repository,
    repo_summary: RepoSummaryResponse,
    now_unix: u64,
    secret: String,
    push_secret: String,
) -> RepoInitResponse {
    let token = repo
        .first_push_token
        .as_ref()
        .map(|stored_token| first_push_token_response(stored_token, now_unix, Some(secret)));
    let push_token = repo
        .git_push_token
        .as_ref()
        .map(|stored_token| git_push_token_response(stored_token, Some(push_secret)));

    RepoInitResponse {
        git_remote_url: repo_summary.git_remote_url.clone(),
        remote_name: "scope".to_string(),
        push_branch: "main".to_string(),
        repo: repo_summary,
        token,
        push_token,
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

pub(crate) fn first_push_token_response(
    token: &FirstPushToken,
    now_unix: u64,
    secret: Option<String>,
) -> FirstPushTokenResponse {
    let status = token.status_at(now_unix);
    let secret = if status == scope_domain::repository::credentials::FirstPushTokenStatus::Active {
        secret
    } else {
        None
    };

    FirstPushTokenResponse {
        status: status.into(),
        created_at_unix: token.created_at_unix,
        expires_at_unix: token.expires_at_unix,
        used_at_unix: token.used_at_unix,
        secret,
    }
}

pub(crate) fn git_push_token_response(
    token: &GitPushToken,
    secret: Option<String>,
) -> GitPushTokenResponse {
    GitPushTokenResponse {
        created_at_unix: token.created_at_unix,
        secret,
    }
}
