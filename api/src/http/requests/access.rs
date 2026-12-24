use crate::{
    error::ApiError,
    http::request_state::MainCheckTarget,
    http::responses::{RequestGateOutcomes, RequestMains, request_response},
    state::AppState,
};
use axum::Json;
use scope_api_contract::{
    RequestActorSummaryResponse, RequestInviteeResponse, RequestMutationResponse,
    RequestSummaryResponse,
};
use scope_domain::{
    repository::access::{RepositoryAccess, RepositoryAccessContext},
    requests::{Request, RequestMergeSubject, RequestViewer, request_policy},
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

pub(super) async fn current_main_oid_for_view(
    state: &AppState,
    repo: &RepositoryReadPolicy,
    view: ViewId,
) -> Result<Option<String>, ApiError> {
    if !repo.context.can_read_view(&view) {
        return Err(ApiError::forbidden("view access required"));
    }
    state
        .metadata
        .repositories()
        .repository_main_oid_for_view(&repo.context, &view)
        .await
        .map_err(Into::into)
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

async fn request_viewer<'a>(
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

pub(crate) async fn request_mutation_response(
    state: &AppState,
    repo: &RepositoryAccessContext,
    viewer_user_id: &str,
    request: Request,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let current_main_oid = current_main_oid_for_context(state, repo).await?;
    let request =
        request_summary_for_user(state, repo, viewer_user_id, request, current_main_oid).await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(super) async fn request_summary_for_user(
    state: &AppState,
    repo: &RepositoryAccessContext,
    viewer_user_id: &str,
    mut request: Request,
    current_main_oid: Option<String>,
) -> Result<RequestSummaryResponse, ApiError> {
    let viewer = request_viewer(
        state,
        &request.id,
        repo.access.clone(),
        Some(viewer_user_id),
    )
    .await?;
    let views = &repo.views;
    let policy = request_policy(&request, viewer.clone(), views);
    let invitees = if policy.invitees_visible {
        state
            .metadata
            .requests()
            .request_invitees(&request.id)
            .await?
            .into_iter()
            .map(request_invitee_response)
            .collect()
    } else {
        Vec::new()
    };
    let checks = crate::use_cases::request_checks::recorded_checks_view(state, &request)
        .await?
        .outcome;
    let reviews = state
        .metadata
        .requests()
        .request_reviews_outcome(&request, views)
        .await?;
    let view_mains = state
        .metadata
        .requests()
        .request_view_mains(&request.repo_id)
        .await?;
    let outcomes = RequestGateOutcomes { checks, reviews };
    let target = policy
        .change_visible
        .then(|| {
            MainCheckTarget::new(
                repo,
                &request.id,
                request.change.as_ref(),
                RequestMergeSubject::new(&request, &view_mains),
            )
        })
        .flatten();
    let check = MainCheckTarget::check_all(
        state,
        repo,
        current_main_oid.as_deref(),
        target.into_iter().collect(),
    )
    .await
    .remove(&request.id)
    .unwrap_or_default();
    if let Some(change) = &mut request.change {
        change.apply_main_check(&check);
    }
    request_response(
        request,
        viewer,
        views,
        RequestMains {
            viewer_main_oid: current_main_oid.as_deref(),
            view_mains: &view_mains,
            check: &check,
        },
        invitees,
        outcomes,
        repo.record.lifecycle_state,
    )
}
