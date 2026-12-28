use crate::after_commit::AfterCommit;
use crate::{
    auth::Viewer,
    error::ApiError,
    http::extract::find_read_access,
    http::{
        extract::{
            ActorJson, ActorRequest, CallerJson, RepoPath, RequestPath, ScopeCaller, ScopeUser,
            UserJson, WithBody, paginate,
        },
        responses::*,
    },
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{
        request_lifecycle as lifecycle,
        request_merge::{self, MergeRequestCommand, MergeRequestResult},
    },
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use scope_api_contract::{
    AddRequestInviteeRequest, AttachRequestChangeRequest, CloseRequestQuery,
    CreateRequestAskRequest, EditRequestIdentityRequest, LeaveRequestResponse, MergeRequestRequest,
    RemoveRequestInviteeRequest, RequestCloseResponse, RequestDetailResponse,
    RequestInviteeMutationResponse, RequestListResponse, RequestMutationResponse,
    StartRequestRequest, SubmitRequestRequest,
};
use scope_domain::requests::{
    AttachRequestChangeInput, CloseRequestMutation, EditRequestIdentityInput,
    REQUEST_LIST_DEFAULT_PAGE_SIZE, REQUEST_LIST_MAX_PAGE_SIZE, RequestChecksOutcome,
    RequestReference, RequestReviewsOutcome, RequestState, RequestViewer, RequestWorkInput,
    StartRequestInput, ensure_named_requests_within_limit, request_actor_role,
    validate_start_request_view,
};
use scope_domain::views::ViewId;
use scope_postgres::db::{
    MergerView, OpenNativeAskCommand, RepositoryReadPolicy, RequestListCursor,
};
use serde::Deserialize;

mod access;
mod list_reads;
pub(crate) use access::{
    current_main_oid_for_context, request_invitee_response, request_mutation_response,
    visible_request, visible_request_change,
};
use access::{current_main_oid_for_view, request_summary_for_user};
pub(crate) use list_reads::RequestListReads;

#[derive(Debug, Deserialize)]
pub(crate) struct RequestListQuery {
    pub(crate) cursor: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) name: Option<String>,
}

pub(crate) async fn list_requests(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    Query(query): Query<RequestListQuery>,
    viewer: Viewer,
) -> Result<Json<RequestListResponse>, ApiError> {
    let repo = find_read_access(&state, &owner, &repo_name, viewer.user_id()).await?;
    let viewer_user_id = viewer.user_id();
    let after = query
        .cursor
        .as_deref()
        .map(parse_request_list_cursor)
        .transpose()?;
    let limit = query
        .limit
        .unwrap_or(REQUEST_LIST_DEFAULT_PAGE_SIZE)
        .clamp(1, REQUEST_LIST_MAX_PAGE_SIZE);
    let requests = state
        .metadata
        .requests()
        .request_list_page(scope_postgres::db::RequestListPageQuery {
            repo_id: &repo.record.id,
            viewer_user_id,
            access: repo.access.clone(),
            views: &repo.views,
            after,
            name: query.name.as_deref(),
            limit: (limit + 1) as u64,
        })
        .await?;
    let (requests, next_cursor) = paginate(requests, limit, |request| match after {
        Some(RequestListCursor::LegacyId(_)) => format!("v1:{}", request.id),
        _ => format!("v2:{}:{}", request.created_at_unix, request.id),
    });
    let mut reads = RequestListReads::load(&state, &repo, viewer_user_id, &requests).await?;
    let list_viewer = RequestViewer::new(repo.access.clone(), viewer_user_id, false);
    let requests = requests
        .into_iter()
        .map(|mut request| {
            let facts = reads.take_facts(&mut request);
            let mains = reads.mains(&request.id);
            request_list_item_response(
                request,
                &list_viewer,
                &repo.views,
                mains,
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

fn parse_request_list_cursor(value: &str) -> Result<RequestListCursor<'_>, ApiError> {
    let Some(position) = value.strip_prefix("v2:") else {
        return parse_request_id_cursor(value).map(RequestListCursor::LegacyId);
    };
    let invalid = || ApiError::bad_request("invalid request list cursor");
    let (timestamp, id) = position.split_once(':').ok_or_else(invalid)?;
    if !timestamp.bytes().all(|byte| byte.is_ascii_digit()) || id.is_empty() || id.contains(':') {
        return Err(invalid());
    }
    Ok(RequestListCursor::Created {
        created_at_unix: timestamp.parse().map_err(|_| invalid())?,
        id,
    })
}

pub(super) fn parse_request_id_cursor(value: &str) -> Result<&str, ApiError> {
    value
        .strip_prefix("v1:")
        .filter(|id| !id.is_empty() && !id.contains(':'))
        .ok_or_else(|| ApiError::bad_request("invalid request list cursor"))
}

pub(crate) async fn get_request(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    viewer: Viewer,
) -> Result<Json<RequestDetailResponse>, ApiError> {
    let request_id = referenced_request_id(
        &state,
        &scope_domain::repository::repo_id(&owner, &repo_name),
        &request_id,
    )
    .await?;
    let snapshot =
        super::request_state::load(&state, viewer.user_id(), &owner, &repo_name, &request_id)
            .await?;
    super::request_state::full_detail_response(&state, &snapshot)
        .await
        .map(Json)
}

pub(crate) async fn submit_request(
    State(state): State<AppState>,
    WithBody(actor, _): ActorJson<SubmitRequestRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let ActorRequest {
        user,
        source,
        repo,
        request,
        ..
    } = actor;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let mutation = lifecycle::submit_request(&state, &repo, &request, &user.id, source).await?;
    request_mutation_response(&state, &repo, &user.id, mutation.request, current_main_oid).await
}

pub(crate) async fn reopen_request(
    State(state): State<AppState>,
    actor: ActorRequest,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let ActorRequest {
        user,
        source,
        repo,
        request,
        ..
    } = actor;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
    let mutation =
        crate::use_cases::request_reopen::reopen_request(&state, &repo, &request, &user.id, source)
            .await?;
    request_mutation_response(&state, &repo, &user.id, mutation.request, current_main_oid).await
}

pub(crate) async fn merge_request(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    WithBody(caller, input): WithBody<ScopeCaller, Option<Json<MergeRequestRequest>>>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let result = request_merge::merge_request(
        &state,
        MergeRequestCommand {
            owner,
            repo_name,
            request_id,
            actor_user_id: caller.user.id,
            expected_head_oid: input
                .as_ref()
                .map(|Json(input)| input.expected_head_oid.as_str().to_string()),
            expected_alternative_revision_ids: input
                .map(|Json(input)| input.expected_alternative_revision_ids)
                .unwrap_or_default(),
            expected_auto_merge: None,
            source: caller.source,
        },
    )
    .await?;
    merge_response(result)
}

fn merge_response(result: MergeRequestResult) -> Result<Json<RequestMutationResponse>, ApiError> {
    let MergerView {
        repository,
        main_oid,
    } = result.merger;
    let request = request_response(
        result.request,
        RequestViewer::new(repository.access, Some(&result.actor_user_id), false),
        &repository.views,
        RequestMains {
            viewer_main_oid: Some(&main_oid),
            view_mains: &Default::default(),
            check: &Default::default(),
        },
        Vec::new(),
        RequestGateOutcomes {
            checks: RequestChecksOutcome::Clear,
            reviews: RequestReviewsOutcome::Clear,
        },
        repository.record.lifecycle_state,
    )?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn close_request(
    State(state): State<AppState>,
    Path(path): RequestPath,
    Query(query): Query<CloseRequestQuery>,
    caller: ScopeCaller,
) -> Result<Json<RequestCloseResponse>, ApiError> {
    let ActorRequest {
        user,
        source,
        repo,
        request,
        ..
    } = ActorRequest::load(&state, caller, path).await?;
    let current_main_oid = if request.state() == RequestState::Draft {
        None
    } else {
        current_main_oid_for_context(&state, &repo).await?
    };
    let mutation = crate::use_cases::request_lifecycle::close_request(
        &state,
        &repo,
        &request,
        &user.id,
        query.reason.map(Into::into),
        referenced_request_ids(&state, &repo.record.id, query.named_request.as_slice())
            .await?
            .pop(),
        source,
    )
    .await?;
    let request = match mutation {
        CloseRequestMutation::DeletedDraft { .. } => None,
        CloseRequestMutation::Closed { request, .. } => Some(
            request_summary_for_user(&state, &repo, &user.id, request, current_main_oid).await?,
        ),
    };
    Ok(Json(RequestCloseResponse {
        deleted: request.is_none(),
        request,
    }))
}

pub(crate) async fn start_request(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    WithBody(ScopeCaller { user, source }, Json(input)): CallerJson<StartRequestRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, Some(&user.id)).await?;
    let access = repo.context.access.clone();
    let view: ViewId = input.view.into();
    let author_view = access.required_reader_view()?.clone();
    validate_start_request_view(
        request_actor_role(access.clone()),
        &author_view,
        &view,
        &repo.context.views,
    )
    .map_err(|error| ApiError::forbidden(error.message))?;
    let main_ancestor_oid = current_main_oid_for_view(&state, &repo, view.clone())
        .await?
        .ok_or_else(|| ApiError::conflict("repo has no main branch to base a request on"))?;
    let infer_base = input.base.is_none();
    let base: scope_domain::requests::RequestBase = match input.base {
        Some(scope_api_contract::RequestBase::Main { .. }) if input.alternative_to.is_some() => {
            scope_domain::requests::RequestBase::Main {
                review_base_oid: main_ancestor_oid.clone(),
            }
        }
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
    let request_id = crate::persistence::generate_prefixed_id("req")?;
    let now_unix = unix_now()?;
    let resolves = referenced_request_ids(&state, &repo.context.record.id, &input.resolves).await?;
    let alternative_to = match input.alternative_to {
        Some(reference) => {
            Some(referenced_request_id(&state, &repo.context.record.id, &reference).await?)
        }
        None => None,
    };
    ensure_named_requests_within_limit(input.derived_from.len())?;
    let mutation = lifecycle::start_request(
        &state,
        &repo.context.incarnation(),
        scope_postgres::db::StartRequestLinks {
            resolves,
            alternative_to,
            infer_base,
            derived_from: input
                .derived_from
                .into_iter()
                .map(|source| (source.request_id, source.revision_id))
                .collect(),
        },
        StartRequestInput {
            id: request_id.clone(),
            repo_id: repo.context.record.id.clone(),
            name: input.name,
            author_user_id: user.id.clone(),
            title: input.title,
            description_markdown: input.description_markdown,
            author_role: request_actor_role(access),
            author_view,
            view,
            base,
            main_ancestor_oid,
            event_id: crate::persistence::generate_prefixed_id("event_request_started")?,
            now_unix,
        },
        source,
    )
    .await?;
    let request = request_summary_for_user(
        &state,
        &repo.context,
        &user.id,
        mutation.request,
        current_main_oid,
    )
    .await?;
    Ok(Json(RequestMutationResponse { request }))
}

pub(crate) async fn open_request_ask(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    WithBody(ScopeUser(user), Json(input)): UserJson<CreateRequestAskRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, Some(&user.id)).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo.context).await?;
    let mutation = lifecycle::open_native_ask(
        &state,
        &repo.context.incarnation(),
        OpenNativeAskCommand {
            id: crate::persistence::generate_prefixed_id("req")?,
            repo_id: repo.context.record.id.clone(),
            asker_user_id: user.id.clone(),
            title: input.title,
            text_markdown: input.text_markdown,
            view: input.view.map(Into::into),
            event_id: crate::persistence::generate_prefixed_id("event_request_started")?,
            now_unix: unix_now()?,
        },
    )
    .await?;
    request_mutation_response(
        &state,
        &repo.context,
        &user.id,
        mutation.request,
        current_main_oid,
    )
    .await
}

pub(crate) async fn edit_request_identity(
    State(state): State<AppState>,
    WithBody(actor, Json(input)): ActorJson<EditRequestIdentityRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let current_main_oid = current_main_oid_for_context(&state, &actor.repo).await?;
    let mutation = lifecycle::edit_request_identity(
        &state,
        &actor.repo,
        EditRequestIdentityInput {
            request_id: actor.request.id,
            actor_user_id: actor.user.id.clone(),
            event_id: crate::persistence::generate_prefixed_id("event_request_identity_edited")?,
            title: input.title,
            description_markdown: input.description_markdown,
            expected_description_markdown: input.expected_description_markdown,
            now_unix: unix_now()?,
        },
    )
    .await?;
    request_mutation_response(
        &state,
        &actor.repo,
        &actor.user.id,
        mutation.request,
        current_main_oid,
    )
    .await
}

pub(crate) async fn add_request_invitee(
    State(state): State<AppState>,
    WithBody(actor, Json(input)): ActorJson<AddRequestInviteeRequest>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let current_main_oid = current_main_oid_for_context(&state, &actor.repo).await?;
    let invitee = lifecycle::add_request_invitee(
        &state,
        &actor.repo,
        scope_postgres::db::AddRequestInviteeCommand {
            request_id: actor.request.id.clone(),
            actor_user_id: actor.user.id.clone(),
            target_handle: input.handle,
            now_unix: unix_now()?,
        },
    )
    .await?;
    invitee_mutation_response(&state, actor, invitee, current_main_oid).await
}

pub(crate) async fn remove_request_invitee(
    State(state): State<AppState>,
    WithBody(actor, Json(input)): ActorJson<RemoveRequestInviteeRequest>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let current_main_oid = current_main_oid_for_context(&state, &actor.repo).await?;
    let invitee = lifecycle::remove_request_invitee(
        &state,
        &actor.repo,
        scope_postgres::db::RemoveRequestInviteeCommand {
            request_id: actor.request.id.clone(),
            actor_user_id: actor.user.id.clone(),
            target_handle: input.handle,
        },
    )
    .await?;
    invitee_mutation_response(&state, actor, invitee, current_main_oid).await
}

pub(crate) async fn leave_request(
    State(state): State<AppState>,
    actor: ActorRequest,
) -> Result<Json<LeaveRequestResponse>, ApiError> {
    let invitee = state
        .metadata
        .requests()
        .leave_request(scope_postgres::db::LeaveRequestCommand {
            request_id: actor.request.id,
            actor_user_id: actor.user.id,
        })
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &actor.repo.incarnation(),
        RepoChangeReason::RequestInviteeLeft,
    )]);
    Ok(Json(LeaveRequestResponse {
        invitee: request_invitee_response(invitee),
    }))
}

pub(crate) async fn start_request_work(
    State(state): State<AppState>,
    actor: ActorRequest,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let input = work_input(&actor, "event_request_work_started")?;
    let current_main_oid = current_main_oid_for_context(&state, &actor.repo).await?;
    let mutation = lifecycle::start_work(&state, &actor.repo, input).await?;
    request_mutation_response(
        &state,
        &actor.repo,
        &actor.user.id,
        mutation.request,
        current_main_oid,
    )
    .await
}

pub(crate) async fn release_request_work(
    State(state): State<AppState>,
    actor: ActorRequest,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let input = work_input(&actor, "event_request_work_released")?;
    let current_main_oid = current_main_oid_for_context(&state, &actor.repo).await?;
    let mutation = lifecycle::release_work(&state, &actor.repo, input).await?;
    request_mutation_response(
        &state,
        &actor.repo,
        &actor.user.id,
        mutation.request,
        current_main_oid,
    )
    .await
}

fn work_input(actor: &ActorRequest, event_prefix: &str) -> Result<RequestWorkInput, ApiError> {
    Ok(RequestWorkInput {
        request_id: actor.request.id.clone(),
        actor_user_id: actor.user.id.clone(),
        event_id: crate::persistence::generate_prefixed_id(event_prefix)?,
        now_unix: unix_now()?,
    })
}

pub(crate) async fn attach_request_change(
    State(state): State<AppState>,
    Path((owner, repo_name, reference)): RequestPath,
    WithBody(ScopeUser(user), Json(input)): UserJson<AttachRequestChangeRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, Some(&user.id)).await?;
    let request_id = referenced_request_id(&state, &repo.context.record.id, &reference).await?;
    let (request, _) = visible_request(&state, &repo.context, Some(&user.id), &request_id).await?;
    let main_oid = current_main_oid_for_view(&state, &repo, request.view.clone())
        .await?
        .ok_or_else(|| ApiError::conflict("repo has no main branch to base a request on"))?;
    let current_main_oid = current_main_oid_for_context(&state, &repo.context).await?;
    let mutation = lifecycle::attach_change(
        &state,
        &repo.context,
        AttachRequestChangeInput {
            request_id,
            actor_user_id: user.id.clone(),
            name: input.name,
            main_oid,
            event_id: crate::persistence::generate_prefixed_id("event_request_change_attached")?,
            now_unix: unix_now()?,
        },
    )
    .await?;
    request_mutation_response(
        &state,
        &repo.context,
        &user.id,
        mutation.request,
        current_main_oid,
    )
    .await
}

pub(crate) async fn referenced_request_id(
    state: &AppState,
    repo_id: &str,
    reference: &str,
) -> Result<String, ApiError> {
    let requests = state.metadata.requests();
    let request = match RequestReference::parse(reference) {
        RequestReference::Id(request_id) => return Ok(request_id),
        RequestReference::AskNumber(number) => {
            requests.request_by_ask_number(repo_id, number).await?
        }
        RequestReference::GitHubIssue(number) => {
            requests
                .request_by_github_issue_number(repo_id, number)
                .await?
        }
    };
    Ok(request.map_or_else(|| reference.to_string(), |request| request.id))
}

pub(crate) async fn referenced_request_ids(
    state: &AppState,
    repo_id: &str,
    references: &[String],
) -> Result<Vec<String>, ApiError> {
    ensure_named_requests_within_limit(references.len())?;
    let mut request_ids = Vec::with_capacity(references.len());
    for reference in references {
        request_ids.push(referenced_request_id(state, repo_id, reference).await?);
    }
    Ok(request_ids)
}

async fn invitee_mutation_response(
    state: &AppState,
    actor: ActorRequest,
    invitee: scope_postgres::db::RequestInviteeRead,
    current_main_oid: Option<String>,
) -> Result<Json<RequestInviteeMutationResponse>, ApiError> {
    let request = state
        .metadata
        .requests()
        .request_by_id(&actor.request.id)
        .await?
        .ok_or_else(|| ApiError::not_found("request not found"))?;
    let request = request_summary_for_user(
        state,
        &actor.repo,
        &actor.user.id,
        request,
        current_main_oid,
    )
    .await?;
    let invitee = request_invitee_response(invitee);
    Ok(Json(RequestInviteeMutationResponse { request, invitee }))
}

pub(crate) async fn read_policy(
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

pub(crate) async fn retired_revision_context(
    State(state): State<AppState>,
    Path((owner, repo_name, _)): RequestPath,
    ScopeUser(user): ScopeUser,
) -> ApiError {
    match find_read_access(&state, &owner, &repo_name, Some(&user.id)).await {
        Err(error) => error,
        Ok(_) => ApiError::conflict(
            "request base publication over revision-context is retired; update the Scope CLI and restack with git push",
        ),
    }
}
