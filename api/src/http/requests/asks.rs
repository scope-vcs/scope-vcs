use super::{
    current_main_oid_for_context, read_policy, request_viewer, summary::request_response_for_viewer,
};
use crate::{
    auth::scope::require_scope_user, error::ApiError, persistence::unix_now, state::AppState,
    use_cases::request_start,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::{CreateRequestAskRequest, RequestMutationResponse};
use scope_postgres::db::OpenNativeAskCommand;

pub(crate) async fn open_request_ask(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Json(input): Json<CreateRequestAskRequest>,
) -> Result<Json<RequestMutationResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let repo = read_policy(&state, &owner, &repo_name, Some(&user.id)).await?;
    super::access::ensure_requests_supported(&repo.context.record)?;
    let access = repo.context.access.clone();
    let mutation = request_start::open_native_ask(
        &state,
        &repo.context.incarnation(),
        OpenNativeAskCommand {
            id: crate::persistence_ids::generate_prefixed_id("req")?,
            repo_id: repo.context.record.id.clone(),
            asker_user_id: user.id.clone(),
            title: input.title,
            text_markdown: input.text_markdown,
            view: input.view.map(Into::into),
            event_id: crate::persistence_ids::generate_prefixed_id("event_request_started")?,
            now_unix: unix_now()?,
        },
    )
    .await?;
    let current_main_oid = current_main_oid_for_context(&state, &repo.context).await?;
    let viewer = request_viewer(&state, &mutation.request.id, access, Some(&user.id)).await?;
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
