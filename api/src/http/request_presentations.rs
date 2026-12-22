use super::{
    extract::{RequestPath, find_read_access},
    requests::referenced_request_id,
};
use crate::{
    after_commit::AfterCommit, auth::Viewer, error::ApiError, persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
};
use scope_api_contract::{
    PublishRequestPresentation, RequestPresentationResponse, validate_request_presentation,
};
use scope_domain::requests::attachments::request_attachment_references;

pub(crate) async fn get_request_presentation(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, reference)): RequestPath,
) -> Result<Json<RequestPresentationResponse>, ApiError> {
    let repo_id = scope_domain::repository::repo_id(&owner, &name);
    let request_id = referenced_request_id(&state, &repo_id, &reference).await?;
    let current = state
        .metadata
        .repositories()
        .request_presentation(&repo_id, &request_id, viewer.user_id())
        .await?;
    Ok(Json(RequestPresentationResponse {
        version: current.version,
        revision_id: current.revision_id,
        presentation: current
            .presentation
            .map(serde_json::from_value)
            .transpose()
            .map_err(ApiError::internal)?,
    }))
}

pub(crate) async fn put_request_presentation(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, reference)): RequestPath,
    Json(input): Json<PublishRequestPresentation>,
) -> Result<Json<RequestPresentationResponse>, ApiError> {
    let user_id = viewer
        .user_id()
        .ok_or_else(|| ApiError::unauthorized("sign in required"))?;
    let repo = find_read_access(&state, &owner, &name, Some(user_id)).await?;
    let request_id = referenced_request_id(&state, &repo.record.id, &reference).await?;
    let presentation = input
        .presentation
        .as_ref()
        .map(|presentation| {
            let media =
                validate_request_presentation(presentation).map_err(ApiError::bad_request)?;
            let value = serde_json::to_value(presentation).map_err(ApiError::internal)?;
            Ok::<_, ApiError>((media, value))
        })
        .transpose()?;
    let tx = state
        .metadata
        .requests()
        .begin_request(&request_id, user_id)
        .await?;
    if tx.repository().incarnation() != repo.incarnation() {
        return Err(ApiError::not_found("request not found"));
    }
    let presentation = match presentation {
        Some((media, value)) => {
            let described = request_attachment_references(&tx.request().description_markdown)?;
            if let Some(missing) = media.iter().find(|id| !described.contains(**id)) {
                return Err(ApiError::bad_request(format!(
                    "Add attachment {missing} to the request description before placing it in the presentation"
                )));
            }
            Some(value)
        }
        None => None,
    };
    let version = tx
        .publish_presentation(
            input.expected_version,
            input.expected_revision_id.as_deref(),
            presentation,
            unix_now()?,
        )
        .await?;
    let changed = AfterCommit::request_state(&repo.incarnation(), tx.request());
    tx.commit().await?;
    state.after_commit([changed]);
    Ok(Json(RequestPresentationResponse {
        version,
        revision_id: input.expected_revision_id,
        presentation: input.presentation,
    }))
}
