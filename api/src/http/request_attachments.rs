use crate::{
    auth::{scope::require_scope_user, viewer::Viewer},
    error::ApiError,
    http::requests::{repo_metadata_and_access, visible_request},
    persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::attachments::*;
use scope_domain::requests::attachments::RequestAttachmentLimits;
use scope_postgres::db::{
    FinishRequestAttachmentUploadCommand, PrepareRequestAttachmentCommand, RequestMediaObjectTarget,
};

type RequestPath = (String, String, String);
type AttachmentPath = (String, String, String, String);

async fn request_viewer(
    state: &AppState,
    viewer: &Viewer,
    owner: &str,
    repo_name: &str,
    request_id: &str,
) -> Result<Option<String>, ApiError> {
    let (repo, viewer) = repo_metadata_and_access(state, viewer, owner, repo_name).await?;
    visible_request(state, &repo, viewer.as_deref(), request_id).await?;
    Ok(viewer)
}

pub(crate) async fn limits(
    State(state): State<AppState>,
    Path((owner, repo, request_id)): Path<RequestPath>,
    viewer: Viewer,
) -> Result<Json<RequestAttachmentLimitsResponse>, ApiError> {
    request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    Ok(Json(RequestAttachmentLimits::default().into()))
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Path((owner, repo, request_id)): Path<RequestPath>,
    viewer: Viewer,
) -> Result<Json<RequestAttachmentListResponse>, ApiError> {
    let viewer = request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    let attachments = state
        .metadata
        .media()
        .list_request_attachments_for_viewer(&request_id, viewer.as_deref())
        .await?;
    let media_cache_key = state.media_tokens.media_cache_key(viewer.as_deref());
    Ok(Json(RequestAttachmentListResponse {
        attachments: attachments.into_iter().map(Into::into).collect(),
        media_cache_key,
    }))
}

pub(crate) async fn get(
    State(state): State<AppState>,
    Path((owner, repo, request_id, attachment_id)): Path<AttachmentPath>,
    viewer: Viewer,
) -> Result<Json<RequestAttachmentResponse>, ApiError> {
    let viewer = request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    let attachment = state
        .metadata
        .media()
        .request_attachment_for_viewer(&request_id, &attachment_id, viewer.as_deref())
        .await?
        .ok_or_else(|| ApiError::not_found("attachment not found"))?;
    Ok(Json(attachment.into()))
}

pub(crate) async fn prepare(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo, request_id)): Path<RequestPath>,
    Json(input): Json<PrepareRequestAttachmentRequest>,
) -> Result<Json<PrepareRequestAttachmentResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let viewer = Viewer::signed_in(user.clone());
    request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    let now = unix_now()?;
    let limits = RequestAttachmentLimits::default();
    let prepared = state
        .metadata
        .media()
        .prepare_request_attachment(PrepareRequestAttachmentCommand {
            attachment_id: crate::persistence_ids::generate_prefixed_id("attachment")?,
            upload_id: crate::persistence_ids::generate_prefixed_id("upload")?,
            operation_id: input.operation_id,
            request_id,
            actor_user_id: user.id,
            target: input.target.try_into()?,
            filename: input.filename,
            declared_media_type: input.declared_media_type,
            size_bytes: input.size_bytes,
            sha256: input.sha256,
            now_unix: now,
        })
        .await?;
    let expires_at_unix = crate::media_grants::media_grant_expires_at(now)?;
    let grant = state
        .media_tokens
        .sign_upload_grant(&RequestAttachmentUploadGrantClaims {
            attachment_id: prepared.attachment.id.clone(),
            repository_id: prepared.attachment.repository_id.clone(),
            request_id: prepared.attachment.request_id.clone(),
            uploader_user_id: prepared.attachment.uploader_user_id.clone(),
            upload_id: prepared.upload_id.clone(),
            expires_at_unix,
        })?;
    Ok(Json(PrepareRequestAttachmentResponse {
        attachment: prepared.attachment.into(),
        transfer: RequestAttachmentTransferResponse {
            upload_id: prepared.upload_id,
            media_base_url: state.git_public_url.to_string(),
            grant,
            expires_at_unix,
            preferred_part_bytes: limits.preferred_part_bytes,
            max_concurrent_parts: limits.max_concurrent_parts,
            acknowledged_parts: prepared
                .acknowledged_parts
                .into_iter()
                .map(Into::into)
                .collect(),
        },
    }))
}

pub(crate) async fn finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo, request_id, attachment_id)): Path<AttachmentPath>,
    Json(input): Json<FinishRequestAttachmentRequest>,
) -> Result<Json<RequestAttachmentResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let viewer = Viewer::signed_in(user.clone());
    request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    let attachment = state
        .metadata
        .media()
        .finish_request_attachment_upload(FinishRequestAttachmentUploadCommand {
            request_id,
            attachment_id,
            upload_id: input.upload_id,
            actor_user_id: user.id,
            parts: input.parts.into_iter().map(Into::into).collect(),
            now_unix: unix_now()?,
        })
        .await?;
    Ok(Json(attachment.into()))
}

pub(crate) async fn retry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo, request_id, attachment_id)): Path<AttachmentPath>,
    Json(input): Json<RetryRequestAttachmentRequest>,
) -> Result<Json<RequestAttachmentResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let viewer = Viewer::signed_in(user.clone());
    request_viewer(&state, &viewer, &owner, &repo, &request_id).await?;
    let attachment = state
        .metadata
        .media()
        .retry_request_attachment_processing(
            &request_id,
            &attachment_id,
            &user.id,
            &input.operation_id,
            unix_now()?,
        )
        .await?;
    Ok(Json(attachment.into()))
}

pub(crate) async fn media_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo, request_id, attachment_id)): Path<AttachmentPath>,
    Json(input): Json<CreateRequestAttachmentMediaGrantRequest>,
) -> Result<Json<CreateRequestAttachmentMediaGrantResponse>, ApiError> {
    let viewer = request_viewer(
        &state,
        &Viewer::resolve(&state, &headers).await?,
        &owner,
        &repo,
        &request_id,
    )
    .await?;
    let target = match &input.target {
        RequestAttachmentMediaTarget::Original => RequestMediaObjectTarget::Original,
        RequestAttachmentMediaTarget::Derivative { derivative_id } => {
            RequestMediaObjectTarget::Derivative(derivative_id)
        }
    };
    let (attachment, object) = state
        .metadata
        .media()
        .request_attachment_media_for_viewer(&request_id, &attachment_id, viewer.as_deref(), target)
        .await?
        .ok_or_else(|| ApiError::not_found("attachment not found"))?;
    object.ok_or_else(|| ApiError::not_found("attachment media is not available"))?;
    let expires_at_unix = crate::media_grants::media_grant_expires_at(unix_now()?)?;
    let grant = state
        .media_grants
        .sign(&RequestAttachmentMediaGrantClaims {
            attachment_id: attachment_id.clone(),
            repository_id: attachment.repository_id,
            request_id,
            viewer_user_id: viewer,
            target: input.target.clone(),
            expires_at_unix,
        })?;
    let media_url = state
        .media_grants
        .media_url(&attachment_id, &input.target, &grant)?;
    Ok(Json(CreateRequestAttachmentMediaGrantResponse {
        media_url,
        grant,
        expires_at_unix,
    }))
}
