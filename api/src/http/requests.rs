use crate::after_commit::AfterCommit;
use crate::{
    auth::{scope::require_scope_user, viewer::Viewer},
    error::ApiError,
    http::responses::*,
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{
        request_identity, request_invitee,
        request_merge::{self, MergeRequestCommand, MergeRequestResult},
        request_start, request_submit,
    },
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::{
    AddRequestInviteeRequest, CloseRequestQuery, EditRequestIdentityRequest, LeaveRequestResponse,
    MergeRequestRequest, RemoveRequestInviteeRequest, RequestActorSummaryResponse,
    RequestCloseResponse, RequestDetailResponse, RequestInviteeMutationResponse,
    RequestInviteeResponse, RequestListResponse, RequestMutationResponse, StartRequestRequest,
    SubmitRequestRequest,
};
use scope_domain::requests::EditRequestIdentityInput;
use scope_domain::views::ViewId;
use scope_domain::{
    account::UserAccount,
    repository::access::{RepositoryAccess, RepositoryAccessContext},
    requests::{
        CloseRequestMutation, REQUEST_LIST_DEFAULT_PAGE_SIZE, REQUEST_LIST_MAX_PAGE_SIZE, Request,
        RequestChecksOutcome, RequestReviewsOutcome, RequestViewer, StartRequestInput,
        request_actor_role, request_policy, validate_start_request_view,
    },
};
use scope_postgres::db::RepositoryReadPolicy;
use serde::Deserialize;

mod reopen;
mod summary;
mod work;
pub(crate) use reopen::reopen_request;
use summary::request_response_for_viewer;
pub(crate) use work::{
    attach_request_change, referenced_request_ids, release_request_work, start_request_work,
};

#[derive(Debug, Deserialize)]
pub(crate) struct RequestListQuery {
    pub(crate) cursor: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) name: Option<String>,
}

pub(crate) async fn list_requests(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<RequestListQuery>,
    viewer: Viewer,
) -> Result<Json<RequestListResponse>, ApiError> {
    let (repo, viewer_user_id) =
        repo_metadata_and_access(&state, &viewer, &owner, &repo_name).await?;
    let after_id = query
        .cursor
        .as_deref()
        .map(parse_request_list_cursor)
        .transpose()?;
    let limit = query
        .limit
        .unwrap_or(REQUEST_LIST_DEFAULT_PAGE_SIZE)
        .clamp(1, REQUEST_LIST_MAX_PAGE_SIZE);
    let mut requests = state
        .metadata
        .requests()
        .request_list_page(scope_postgres::db::RequestListPageQuery {
            repo_id: &repo.record.id,
            viewer_user_id: viewer_user_id.as_deref(),
            access: repo.access.clone(),
            views: &repo.views,
            after_id: after_id.as_deref(),
            name: query.name.as_deref(),
            limit: (limit + 1) as u64,
        })
        .await?;
    let has_more = requests.len() > limit;
    requests.truncate(limit);
    let next_cursor = if has_more {
        requests
            .last()
            .map(|request| encode_request_list_cursor(&request.id))
    } else {
        None
    };
    let current_main_oid = if requests.is_empty() {
        None
    } else {
        current_main_oid_for_context(&state, &repo).await?
    };
    let view_mains = state
        .metadata
        .requests()
        .request_view_mains(&repo.record.id)
        .await?;
    let heads = requests.iter().map(Into::into).collect::<Vec<_>>();
    let checks =
        crate::use_cases::request_checks::checks_outcomes(&state, &repo.record.id, &heads).await?;
    let reviews = crate::use_cases::github::review_bot_statuses::reviews_outcomes(
        &state,
        &repo.record.id,
        &repo.views,
        &heads,
    )
    .await?;
    let mut parents = state
        .metadata
        .requests()
        .request_stack_parents(&repo, viewer_user_id.as_deref(), &requests)
        .await?;
    let list_viewer = RequestViewer::new(repo.access.clone(), viewer_user_id.as_deref(), false);
    let mut diff_stats = crate::use_cases::request_diff_stats::readable_request_diff_stats(
        &state,
        &repo,
        &requests
            .iter()
            .map(|request| request.id.clone())
            .collect::<Vec<_>>(),
    )
    .await?;
    let requests = requests
        .into_iter()
        .map(|request| {
            let checks = checks
                .get(&request.id)
                .copied()
                .unwrap_or(RequestChecksOutcome::NotEvaluated);
            let reviews = reviews
                .get(&request.id)
                .copied()
                .unwrap_or(RequestReviewsOutcome::Clear);
            let facts = RequestListItemFacts {
                outcomes: RequestGateOutcomes { checks, reviews },
                parent: parents.remove(&request.id),
                diff_stat: diff_stats.remove(&request.id),
            };
            request_list_item_response(
                request,
                &list_viewer,
                &repo.views,
                RequestMains {
                    viewer_main_oid: current_main_oid.as_deref(),
                    view_mains: &view_mains,
                },
                repo.record.lifecycle_state,
                facts,
            )
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(Json(RequestListResponse {
        requests,
        next_cursor,
    }))
}

pub(crate) fn parse_request_list_cursor(value: &str) -> Result<String, ApiError> {
    value
        .strip_prefix("v1:")
        .filter(|id| !id.is_empty() && !id.contains(':'))
        .map(str::to_string)
        .ok_or_else(|| ApiError::bad_request("invalid request list cursor"))
}

fn encode_request_list_cursor(last_id: &str) -> String {
    format!("v1:{last_id}")
}

pub(crate) async fn get_request(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    viewer: Viewer,
) -> Result<Json<RequestDetailResponse>, ApiError> {
    let request_id = work::referenced_request_id(
        &state,
        &scope_domain::repository::repo_id(&owner, &repo_name),
        &request_id,
    )
    .await?;
    let snapshot =
        super::request_state::load(&state, &viewer, &owner, &repo_name, &request_id).await?;
    super::request_state::full_detail_response(&state, &snapshot)
        .await
        .map(Json)
}

pub(crate) async fn submit_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(_input): Json<SubmitRequestRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let mutation = request_submit::submit_request(&state, &repo, &request, &user.id).await?;
    let viewer = request_viewer(
        &state,
        &mutation.request.id,
        repo.access.clone(),
        Some(&user.id),
    )
    .await?;
    let request = request_response_for_viewer(
        &state,
        mutation.request,
        viewer,
        &repo.views,
        current_main_oid,
        repo.record.lifecycle_state,
    )
    .await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn merge_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    input: Option<Json<MergeRequestRequest>>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let result = request_merge::merge_request(
        &state,
        MergeRequestCommand {
            owner,
            repo_name,
            request_id,
            actor_user_id: user.id,
            expected_head_oid: input
                .map(|Json(input)| input.expected_head_oid.as_str().to_string()),
            expected_auto_merge: None,
        },
    )
    .await?;
    merge_response(&state, result).await
}

async fn merge_response(
    state: &AppState,
    result: MergeRequestResult,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let current_main_oid = result.main_oid;
    let viewer = request_viewer(
        state,
        &result.request.id,
        result.access.clone(),
        Some(&result.actor_user_id),
    )
    .await?;
    let request = request_response_for_viewer(
        state,
        result.request,
        viewer,
        &result.views,
        current_main_oid,
        scope_domain::repository::RepoLifecycleState::Ready,
    )
    .await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn close_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Query(query): Query<CloseRequestQuery>,
) -> Result<Json<RequestCloseResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let mutation = crate::use_cases::request_close::close_request(
        &state,
        &repo,
        &request,
        &user.id,
        query.reason.map(Into::into),
        referenced_request_ids(&state, &repo.record.id, query.named_request.as_slice())
            .await?
            .pop(),
    )
    .await?;
    match mutation {
        CloseRequestMutation::DeletedDraft { .. } => Ok(Json(RequestCloseResponse {
            deleted: true,
            request: None,
        })),
        CloseRequestMutation::Closed { request, .. } => {
            let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
            let viewer =
                request_viewer(&state, &request.id, repo.access.clone(), Some(&user.id)).await?;
            let request = request_response_for_viewer(
                &state,
                request,
                viewer,
                &repo.views,
                current_main_oid,
                repo.record.lifecycle_state,
            )
            .await?;
            Ok(Json(RequestCloseResponse {
                deleted: false,
                request: Some(request),
            }))
        }
    }
}

pub(crate) async fn start_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Json(input): Json<StartRequestRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let repo = read_policy(&state, &owner, &repo_name, Some(&user.id)).await?;
    let access = repo.context.access.clone();
    let view: ViewId = input.view.into();
    validate_start_request_view(
        request_actor_role(access.clone()),
        &access.view,
        &view,
        &repo.context.views,
    )
    .map_err(|error| ApiError::forbidden(error.message))?;
    let main_ancestor_oid = current_main_oid_for_view(&state, &repo, view.clone())
        .await?
        .ok_or_else(|| ApiError::conflict("repo has no main branch to base a request on"))?;
    let base: scope_domain::requests::RequestBase = match input.base {
        Some(scope_api_contract::RequestBase::Main { review_base_oid })
            if review_base_oid.as_str() != main_ancestor_oid =>
        {
            return Err(ApiError::conflict(
                "main-based request must start at current main",
            ));
        }
        Some(base) => base.into(),
        None => scope_domain::requests::RequestBase::Main {
            review_base_oid: main_ancestor_oid.clone(),
        },
    };
    let current_main_oid = current_main_oid_for_context(&state, &repo.context).await?;
    let request_id = crate::persistence_ids::generate_prefixed_id("req")?;
    let now_unix = unix_now()?;
    let resolves = referenced_request_ids(&state, &repo.context.record.id, &input.resolves).await?;
    let mutation = request_start::start_request(
        &state,
        &repo.context.incarnation(),
        &resolves,
        StartRequestInput {
            id: request_id.clone(),
            repo_id: repo.context.record.id.clone(),
            name: input.name,
            author_user_id: user.id.clone(),
            title: input.title,
            author_role: request_actor_role(access.clone()),
            author_view: access.view.clone(),
            view,
            base,
            main_ancestor_oid,
            event_id: crate::persistence_ids::generate_prefixed_id("event_request_started")?,
            now_unix,
        },
    )
    .await?;
    let viewer =
        request_viewer(&state, &mutation.request.id, access.clone(), Some(&user.id)).await?;
    let request = request_response_for_viewer(
        &state,
        mutation.request,
        viewer,
        &repo.context.views,
        current_main_oid,
        repo.context.record.lifecycle_state,
    )
    .await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn edit_request_identity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<EditRequestIdentityRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let mutation = request_identity::edit_request_identity(
        &state,
        &repo,
        EditRequestIdentityInput {
            request_id: request.id,
            actor_user_id: user.id.clone(),
            event_id: crate::persistence_ids::generate_prefixed_id(
                "event_request_identity_edited",
            )?,
            title: input.title,
            description_markdown: input.description_markdown,
            expected_description_markdown: input.expected_description_markdown,
            now_unix: unix_now()?,
        },
    )
    .await?;
    let viewer = request_viewer(
        &state,
        &mutation.request.id,
        repo.access.clone(),
        Some(&user.id),
    )
    .await?;
    let request = request_response_for_viewer(
        &state,
        mutation.request,
        viewer,
        &repo.views,
        current_main_oid,
        repo.record.lifecycle_state,
    )
    .await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn add_request_invitee(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<AddRequestInviteeRequest>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let (user, repo, _) = actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let invitee = request_invitee::add_request_invitee(
        &state,
        &repo,
        scope_postgres::db::AddRequestInviteeCommand {
            request_id: request_id.clone(),
            actor_user_id: user.id.clone(),
            target_handle: input.handle,
            now_unix: unix_now()?,
        },
    )
    .await?;
    invitee_mutation_response(
        &state,
        &repo,
        &user.id,
        request_id,
        invitee,
        current_main_oid,
    )
    .await
}

pub(crate) async fn remove_request_invitee(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<RemoveRequestInviteeRequest>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let (user, repo, _) = actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let invitee = request_invitee::remove_request_invitee(
        &state,
        &repo,
        scope_postgres::db::RemoveRequestInviteeCommand {
            request_id: request_id.clone(),
            actor_user_id: user.id.clone(),
            target_handle: input.handle,
        },
    )
    .await?;
    invitee_mutation_response(
        &state,
        &repo,
        &user.id,
        request_id,
        invitee,
        current_main_oid,
    )
    .await
}

pub(crate) async fn leave_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
) -> Result<Json<LeaveRequestResponse>, ApiError> {
    let (user, repo, _) = actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let invitee = state
        .metadata
        .requests()
        .leave_request(scope_postgres::db::LeaveRequestCommand {
            request_id: request_id.clone(),
            actor_user_id: user.id.clone(),
        })
        .await?;
    let invitee = request_invitee_response(invitee);
    state.after_commit([AfterCommit::request_summary(
        &repo.incarnation(),
        RepoChangeReason::RequestInviteeLeft,
    )]);
    Ok(Json(LeaveRequestResponse { invitee }))
}

async fn invitee_mutation_response(
    state: &AppState,
    repo: &RepositoryAccessContext,
    viewer_user_id: &str,
    request_id: String,
    invitee: scope_postgres::db::RequestInviteeRead,
    current_main_oid: Option<String>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let request = state
        .metadata
        .requests()
        .request_by_id(&request_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request not found"))?;
    let viewer = request_viewer(
        state,
        &request.id,
        repo.access.clone(),
        Some(viewer_user_id),
    )
    .await?;
    let request = request_response_for_viewer(
        state,
        request,
        viewer,
        &repo.views,
        current_main_oid,
        repo.record.lifecycle_state,
    )
    .await?;
    let invitee = request_invitee_response(invitee);
    Ok(Json(RequestInviteeMutationResponse { request, invitee }))
}

pub(crate) async fn repo_and_access(
    state: &AppState,
    viewer: &Viewer,
    owner: &str,
    repo_name: &str,
) -> Result<(RepositoryReadPolicy, Option<String>), ApiError> {
    let repo = read_policy(state, owner, repo_name, viewer.user_id()).await?;
    Ok((repo, viewer.user_id().map(str::to_string)))
}

async fn read_policy(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    viewer_user_id: Option<&str>,
) -> Result<RepositoryReadPolicy, ApiError> {
    state
        .metadata
        .repositories()
        .repository_read_policy(owner, repo_name, viewer_user_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))
}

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
    let request = visible_request(state, &repo, Some(&user.id), request_id)
        .await?
        .0;
    Ok((user, repo, request))
}

async fn current_main_oid_for_view(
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
