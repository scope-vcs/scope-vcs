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
    PublishRequestPresentation, RequestPresentation, RequestPresentationResponse,
    validate_request_presentation,
};
use serde_json::Value;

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
            .map(decode_stored)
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
    let (media, presentation) = input
        .presentation
        .as_ref()
        .map(|presentation| {
            let media =
                validate_request_presentation(presentation).map_err(ApiError::bad_request)?;
            let value = serde_json::to_value(presentation).map_err(ApiError::internal)?;
            Ok::<_, ApiError>((media, value))
        })
        .transpose()?
        .unzip();
    let tx = state
        .metadata
        .requests()
        .begin_request(&request_id, user_id)
        .await?;
    if tx.repository().incarnation() != repo.incarnation() {
        return Err(ApiError::not_found("request not found"));
    }
    let version = tx
        .publish_presentation(
            input.expected_version,
            input.expected_revision_id.as_deref(),
            presentation,
            &media.unwrap_or_default(),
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

fn decode_stored(mut stored: Value) -> serde_json::Result<RequestPresentation> {
    if let Some(fields) = stored.as_object_mut()
        && let Some(visuals) = fields.remove("demos")
    {
        fields.insert("visuals".into(), visuals);
        if let Some(Value::String(html)) = fields.get_mut("html") {
            *html = html.replace("<scope-demo ", "<scope-visual ");
        }
    }
    serde_json::from_value(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presentations_saved_before_the_rename_still_render() {
        let saved = json!({
            "html": "<main><scope-demo name=\"retry\"/><scope-merge/></main>",
            "demos": {"retry": "<p>Retry</p>"},
        });
        let presentation = decode_stored(saved).unwrap();
        assert!(validate_request_presentation(&presentation).is_ok());
        assert_eq!(presentation.visuals["retry"], "<p>Retry</p>");
    }
}
