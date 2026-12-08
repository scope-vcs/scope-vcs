use super::{
    requests::actor_request,
    responses::{git_oid_response, request_actor_summary_response},
};
use crate::{
    auth::{scope::caller_event_source, viewer::Viewer},
    error::ApiError,
    state::AppState,
    use_cases::request_auto_merge::{self, AutoMergeActor},
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::{
    AuthorizeRequestAutoMergeRequest, CancelRequestAutoMergeRequest,
    RequestAutoMergeIntentResponse, RequestAutoMergeResponse,
};
use scope_domain::requests::{
    RequestViewer, request_actor_role, request_auto_merge_can_cancel, request_auto_merge_can_enable,
};

pub(crate) async fn get(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    viewer: Viewer,
) -> Result<Json<RequestAutoMergeResponse>, ApiError> {
    let snapshot =
        super::request_state::load(&state, &viewer, &owner, &repo_name, &request_id).await?;
    snapshot_response(&snapshot, super::request_state::viewer(&snapshot)).map(Json)
}

pub(crate) async fn authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<AuthorizeRequestAutoMergeRequest>,
) -> Result<Json<RequestAutoMergeResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    crate::http::requests::ensure_requests_supported(&repo.record)?;
    request_auto_merge::authorize(
        &state,
        &request.id,
        AutoMergeActor {
            user_id: &user.id,
            role: request_actor_role(repo.access),
            source: caller_event_source(&headers),
        },
        input.expected_revision_id,
        input.expected_head_oid.as_str().to_string(),
    )
    .await?;
    let snapshot = super::request_state::load(
        &state,
        &Viewer::signed_in(user),
        &owner,
        &repo_name,
        &request.id,
    )
    .await?;
    snapshot_response(&snapshot, super::request_state::viewer(&snapshot)).map(Json)
}

pub(crate) async fn cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<CancelRequestAutoMergeRequest>,
) -> Result<Json<RequestAutoMergeResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    request_auto_merge::cancel(
        &state,
        &request.id,
        AutoMergeActor {
            user_id: &user.id,
            role: request_actor_role(repo.access),
            source: caller_event_source(&headers),
        },
        input.expected_intent_id,
    )
    .await?;
    let snapshot = super::request_state::load(
        &state,
        &Viewer::signed_in(user),
        &owner,
        &repo_name,
        &request.id,
    )
    .await?;
    snapshot_response(&snapshot, super::request_state::viewer(&snapshot)).map(Json)
}

pub(crate) fn snapshot_response(
    snapshot: &scope_postgres::db::RequestStateSnapshot,
    viewer: RequestViewer<'_>,
) -> Result<RequestAutoMergeResponse, ApiError> {
    let readiness = |actor: &RequestViewer<'_>| {
        scope_domain::requests::request_auto_merge_readiness(
            scope_domain::requests::evaluate_merge_gate(
                scope_domain::requests::MergeGateInput::RequestMerge {
                    repository_lifecycle: snapshot.repository.record.lifecycle_state,
                    subject: scope_domain::requests::RequestMergeSubject::new(
                        &snapshot.request,
                        &snapshot.view_mains,
                    ),
                    viewer: actor,
                    views: &snapshot.repository.views,
                    checks: snapshot.checks_outcome(),
                    reviews: snapshot.reviews_outcome(),
                },
            ),
        )
    };
    let views = &snapshot.repository.views;
    let users = &snapshot.users;
    let can_enable = request_auto_merge_can_enable(
        &snapshot.request,
        snapshot.revision.as_ref(),
        snapshot.auto_merge.as_ref(),
        readiness(&viewer),
        viewer.clone(),
        views,
    );
    let can_cancel = request_auto_merge_can_cancel(
        &snapshot.request,
        snapshot.auto_merge.as_ref(),
        viewer.access.is_maintainer(),
    );
    let waiting_reason = snapshot
        .auto_merge
        .as_ref()
        .filter(|intent| intent.is_active())
        .and_then(|intent| {
            let access = snapshot.auto_merge_actor_access.as_ref()?;
            readiness(&RequestViewer::new(
                access.clone(),
                Some(&intent.actor_user_id),
                false,
            ))
            .waiting_reason_message()
        })
        .map(str::to_string);
    let intent = match snapshot.auto_merge.as_ref() {
        Some(intent) => Some(RequestAutoMergeIntentResponse {
            actor: request_actor_summary_response(&intent.actor_user_id, users)?,
            id: intent.id.clone(),
            revision_id: intent.revision_id.clone(),
            head_oid: git_oid_response(intent.head_oid.clone())?,
            status: intent.status.into(),
            reason: intent.reason.map(Into::into),
            created_at_unix: intent.created_at_unix,
            updated_at_unix: intent.updated_at_unix,
        }),
        None => None,
    };
    Ok(RequestAutoMergeResponse {
        request_id: snapshot.request.id.clone(),
        revision_id: snapshot
            .revision
            .as_ref()
            .map(|revision| revision.id.clone()),
        head_oid: super::responses::optional_git_oid_response(snapshot.request.head_oid())?,
        intent,
        waiting_reason,
        can_enable,
        can_cancel,
    })
}
