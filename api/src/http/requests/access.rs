use super::work;
use crate::{
    auth::{scope::require_scope_user, viewer::Viewer},
    error::ApiError,
    state::AppState,
};
use axum::http::HeaderMap;
use scope_api_contract::{RequestActorSummaryResponse, RequestInviteeResponse};
use scope_domain::{
    account::UserAccount,
    repository::access::{RepositoryAccess, RepositoryAccessContext},
    requests::{Request, RequestViewer, request_policy},
    views::ViewId,
};
use scope_postgres::db::RepositoryReadPolicy;

pub(crate) async fn visible_request<'a>(
    state: &AppState,
    repo: &RepositoryAccessContext,
    viewer_user_id: Option<&'a str>,
    request_id: &str,
) -> Result<(Request, RequestViewer<'a>), ApiError> {
    let request = state
        .metadata
        .requests()
        .request_by_id(request_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request not found"))?;
    let viewer = request_viewer(state, &request.id, repo.access.clone(), viewer_user_id).await?;
    if request.repo_id != repo.record.id
        || !request_policy(&request, viewer.clone(), &repo.views).exact_visible
    {
        return Err(ApiError::not_found("request not found"));
    }
    Ok((request, viewer))
}

pub(crate) async fn visible_request_change<'a>(
    state: &AppState,
    repo: &RepositoryAccessContext,
    viewer_user_id: Option<&'a str>,
    request_id: &str,
) -> Result<(Request, RequestViewer<'a>), ApiError> {
    let (request, viewer) = visible_request(state, repo, viewer_user_id, request_id).await?;
    if !request_policy(&request, viewer.clone(), &repo.views).change_visible {
        return Err(ApiError::not_found("request not found"));
    }
    Ok((request, viewer))
}

pub(crate) async fn actor_request(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    request_id: &str,
) -> Result<(UserAccount, RepositoryAccessContext, Request), ApiError> {
    let user = require_scope_user(state, headers).await?;
    let repo =
        crate::repo_access::find_read_access(state, owner, repo_name, Some(&user.id)).await?;
    let request_id = work::referenced_request_id(state, &repo.record.id, request_id).await?;
    let request = visible_request(state, &repo, Some(&user.id), &request_id)
        .await?
        .0;
    Ok((user, repo, request))
}

pub(crate) fn ensure_requests_supported(
    record: &scope_domain::repository::RepoRecord,
) -> Result<(), ApiError> {
    if record.vcs_backend == scope_domain::repository::VcsBackend::Native {
        return Err(crate::vcs::web::requests_unavailable());
    }
    Ok(())
}

pub(super) async fn current_main_oid_for_view(
    state: &AppState,
    repo: &RepositoryReadPolicy,
    view: ViewId,
) -> Result<Option<String>, ApiError> {
    if !repo.context.can_read_view(&view) {
        return Err(ApiError::forbidden("view access required"));
    }
    ensure_requests_supported(&repo.context.record)?;
    state
        .metadata
        .repositories()
        .repository_main_oid_for_view(&repo.context, &view)
        .await
        .map_err(Into::into)
}

pub(crate) async fn repo_metadata_and_access(
    state: &AppState,
    viewer: &Viewer,
    owner: &str,
    repo_name: &str,
) -> Result<(RepositoryAccessContext, Option<String>), ApiError> {
    let repo =
        crate::repo_access::find_read_access(state, owner, repo_name, viewer.user_id()).await?;
    Ok((repo, viewer.user_id().map(str::to_string)))
}

pub(crate) async fn current_main_oid_for_context(
    state: &AppState,
    repo: &RepositoryAccessContext,
) -> Result<Option<String>, ApiError> {
    Ok(state
        .metadata
        .repositories()
        .repository_main_oid(repo)
        .await?)
}

pub(crate) fn request_invitee_response(
    read: scope_postgres::db::RequestInviteeRead,
) -> RequestInviteeResponse {
    RequestInviteeResponse {
        user: RequestActorSummaryResponse {
            id: read.user.id,
            handle: read.user.handle,
        },
        invited_by_user_id: read.invitee.invited_by_user_id,
        created_at_unix: read.invitee.created_at_unix,
    }
}

pub(crate) async fn request_viewer<'a>(
    state: &AppState,
    request_id: &str,
    access: RepositoryAccess,
    user_id: Option<&'a str>,
) -> Result<RequestViewer<'a>, ApiError> {
    let is_invitee = match user_id {
        Some(user_id) => {
            state
                .metadata
                .requests()
                .request_is_invitee(request_id, user_id)
                .await?
        }
        None => false,
    };
    Ok(RequestViewer::new(access, user_id, is_invitee))
}
