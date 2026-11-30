use super::{
    actor_request, current_main_oid_for_context, request_viewer,
    summary::request_response_for_viewer,
};
use crate::{error::ApiError, state::AppState};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::RequestMutationResponse;

pub(crate) async fn reopen_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let (user, repo, request) =
        actor_request(&state, &headers, &owner, &repo_name, &request_id).await?;
    let mutation =
        crate::use_cases::request_reopen::reopen_request(&state, &repo, &request, &user.id).await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo).await?;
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
