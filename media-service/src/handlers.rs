use crate::{
    AppState,
    error::{media_metadata_error, media_not_found, media_storage_error},
    ranges::{RequestedRange, requested_range},
};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{
        HeaderMap, HeaderValue, Method, StatusCode,
        header::{
            ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE,
            CONTENT_TYPE, ETAG, IF_NONE_MATCH,
        },
    },
    response::{IntoResponse, Response},
};
use scope_api_contract::{RequestAttachmentMediaTarget, RequestAttachmentPartReceiptResponse};
use scope_domain::requests::attachments::RequestMediaObject;
use scope_media_storage::{MAX_CHUNK_BYTES, MEDIA_PUT_TIMEOUT, MediaStorage, WriteAttempt};
use scope_postgres::db::{
    AttachmentUploadSession, RequestMediaObjectTarget, ReserveUploadPartResult, StorePartResult,
};
use scope_service_runtime::{http::ServiceError, random_hex, unix_now};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_stream::StreamExt;

const UPLOAD_ADMISSION_WAIT: Duration = Duration::from_secs(30);
const READ_ADMISSION_WAIT: Duration = Duration::from_secs(10);
const UPLOAD_BODY_STALL: Duration = Duration::from_secs(20);
const UPLOAD_BODY_DEADLINE: Duration = Duration::from_secs(600);

#[derive(Deserialize)]
pub(crate) struct GrantQuery {
    grant: String,
}

pub(crate) async fn healthz() -> StatusCode {
    StatusCode::NO_CONTENT
}

pub(crate) async fn readyz(State(state): State<AppState>) -> Result<StatusCode, ServiceError> {
    state.metadata.admin().readiness_check().await?;
    state
        .storage
        .readiness_check()
        .await
        .map_err(media_storage_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn put_upload_part(
    State(state): State<AppState>,
    Path((upload_id, part_number)): Path<(String, u32)>,
    request: axum::extract::Request,
) -> Result<Json<RequestAttachmentPartReceiptResponse>, ServiceError> {
    let claims = state
        .verifier
        .verify_upload(request.headers(), &upload_id, unix_now()?)?;
    state
        .metadata
        .media()
        .request_attachment_for_viewer(
            &claims.request_id,
            &claims.attachment_id,
            Some(&claims.uploader_user_id),
        )
        .await
        .map_err(media_metadata_error)?
        .filter(|authorized| {
            authorized.repository_id == claims.repository_id
                && authorized.upload_id == claims.upload_id
                && authorized.uploader_user_id == claims.uploader_user_id
        })
        .ok_or_else(media_not_found)?;
    let _permit = admit(
        &state.upload_slots,
        UPLOAD_ADMISSION_WAIT,
        "media upload capacity is busy; retry the part",
    )
    .await?;
    let part_bytes = buffer_upload_body(request).await?;
    let attempt = WriteAttempt::new(&claims.attachment_id, "original", &claims.upload_id)
        .map_err(media_storage_error)?;
    let planned = state
        .storage
        .plan_part(&attempt, part_number, &part_bytes)
        .map_err(media_storage_error)?;
    let write_token = random_hex("mpw_", 16).map_err(|error| {
        ServiceError::internal(format!("media token generation failed: {error}"))
    })?;
    let write_started_at_unix = unix_now()?;
    let write_expires_at_unix = write_started_at_unix
        .checked_add(MEDIA_PUT_TIMEOUT.as_secs())
        .ok_or_else(|| ServiceError::internal("media part write expiry overflowed"))?;
    let reserved = match state
        .metadata
        .media()
        .reserve_upload_part(
            AttachmentUploadSession {
                attachment_id: &claims.attachment_id,
                upload_id: &claims.upload_id,
                uploader_user_id: &claims.uploader_user_id,
            },
            planned,
            &write_token,
            write_started_at_unix,
            write_expires_at_unix,
        )
        .await
        .map_err(media_metadata_error)?
    {
        ReserveUploadPartResult::Write(part) => part,
        ReserveUploadPartResult::Stored(part) => return Ok(Json(part.receipt.into())),
        ReserveUploadPartResult::Busy => {
            return Err(ServiceError::unavailable(
                "media part is already being stored; retry",
            ));
        }
    };
    if let Err(error) = state.storage.write_part(&reserved, part_bytes).await {
        let released = match unix_now() {
            Ok(now_unix) => state
                .metadata
                .media()
                .release_upload_part_write(
                    &claims.attachment_id,
                    part_number,
                    &write_token,
                    now_unix,
                )
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(release_error) = released {
            tracing::warn!(%release_error, "releasing a failed media part write failed");
        }
        return Err(media_storage_error(error));
    }
    let store_result = state
        .metadata
        .media()
        .mark_upload_part_stored(
            AttachmentUploadSession {
                attachment_id: &claims.attachment_id,
                upload_id: &claims.upload_id,
                uploader_user_id: &claims.uploader_user_id,
            },
            part_number,
            &reserved.object_key,
            &write_token,
            unix_now()?,
        )
        .await
        .map_err(media_metadata_error);
    match store_result {
        Ok(StorePartResult::Recorded | StorePartResult::AlreadyRecorded(_)) => {}
        Ok(StorePartResult::WriteLeaseLost) => {
            state
                .storage
                .delete_object_key(&reserved.object_key)
                .await
                .map_err(media_storage_error)?;
            return Err(ServiceError::conflict(
                "media part write lease was lost; retry the part",
            ));
        }
        Err(error) => return Err(error),
    }
    Ok(Json(reserved.receipt.into()))
}

async fn admit(
    slots: &Arc<Semaphore>,
    wait: Duration,
    busy: &'static str,
) -> Result<OwnedSemaphorePermit, ServiceError> {
    tokio::time::timeout(wait, slots.clone().acquire_owned())
        .await
        .map_err(|_| ServiceError::unavailable(busy))?
        .map_err(|_| ServiceError::internal("media admission pool is closed"))
}

async fn buffer_upload_body(request: axum::extract::Request) -> Result<Vec<u8>, ServiceError> {
    let declared = request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<usize>().ok())
        .unwrap_or(0);
    let mut stream = request.into_body().into_data_stream();
    let mut bytes = Vec::with_capacity(declared.min(MAX_CHUNK_BYTES));
    let timed_out = || ServiceError::request_timeout("media part body timed out");
    tokio::time::timeout(UPLOAD_BODY_DEADLINE, async {
        while let Some(frame) = tokio::time::timeout(UPLOAD_BODY_STALL, stream.next())
            .await
            .map_err(|_| timed_out())?
        {
            let frame =
                frame.map_err(|_| ServiceError::bad_request("media part body was interrupted"))?;
            if bytes.len() + frame.len() > MAX_CHUNK_BYTES {
                return Err(ServiceError::payload_too_large(
                    "media part exceeds the 8 MiB limit",
                ));
            }
            bytes.extend_from_slice(&frame);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| timed_out())?
}

pub(crate) async fn original(
    state: State<AppState>,
    path: Path<String>,
    query: Query<GrantQuery>,
    headers: HeaderMap,
    method: Method,
) -> Result<Response, ServiceError> {
    serve_media(state.0, path.0, None, query.0.grant, headers, method).await
}

pub(crate) async fn derivative(
    state: State<AppState>,
    Path((attachment_id, derivative_id)): Path<(String, String)>,
    query: Query<GrantQuery>,
    headers: HeaderMap,
    method: Method,
) -> Result<Response, ServiceError> {
    serve_media(
        state.0,
        attachment_id,
        Some(derivative_id),
        query.0.grant,
        headers,
        method,
    )
    .await
}

async fn serve_media(
    state: AppState,
    attachment_id: String,
    derivative_id: Option<String>,
    grant: String,
    headers: HeaderMap,
    method: Method,
) -> Result<Response, ServiceError> {
    let now_unix = unix_now()?;
    let target = match &derivative_id {
        Some(derivative_id) => RequestAttachmentMediaTarget::Derivative {
            derivative_id: derivative_id.clone(),
        },
        None => RequestAttachmentMediaTarget::Original,
    };
    let claims = state
        .verifier
        .verify_media(&grant, &attachment_id, &target, now_unix)?;
    let db_target = match derivative_id.as_deref() {
        Some(id) => RequestMediaObjectTarget::Derivative(id),
        None => RequestMediaObjectTarget::Original,
    };
    let (attachment, object) = state
        .metadata
        .media()
        .request_attachment_media_for_viewer(
            &claims.request_id,
            &attachment_id,
            claims.viewer_user_id.as_deref(),
            db_target,
        )
        .await
        .map_err(media_metadata_error)?
        .filter(|(attachment, _)| attachment.repository_id == claims.repository_id)
        .ok_or_else(media_not_found)?;
    let object = object.ok_or_else(media_not_found)?;
    let original_filename = derivative_id.is_none().then_some(attachment.filename);
    respond_with_object(
        &state.storage,
        &state.read_slots,
        &object,
        &headers,
        method,
        cache_headers(&object)?,
        original_filename.as_deref(),
    )
    .await
}

async fn respond_with_object(
    storage: &MediaStorage,
    read_slots: &Arc<Semaphore>,
    object: &RequestMediaObject,
    request_headers: &HeaderMap,
    method: Method,
    cache_headers: HeaderMap,
    download_filename: Option<&str>,
) -> Result<Response, ServiceError> {
    if matches!(method, Method::GET | Method::HEAD)
        && matches_if_none_match(request_headers, &cache_headers[ETAG])
    {
        return Ok((StatusCode::NOT_MODIFIED, cache_headers).into_response());
    }
    let range = requested_range(
        request_headers,
        object.plaintext_bytes,
        &cache_headers[ETAG],
    )?;
    let permit = if method == Method::GET && object.plaintext_bytes > 0 {
        Some(
            admit(
                read_slots,
                READ_ADMISSION_WAIT,
                "media read capacity is busy; retry",
            )
            .await?,
        )
    } else {
        None
    };
    media_response(
        storage,
        object,
        range,
        method,
        permit,
        cache_headers,
        download_filename,
    )
}

fn cache_headers(object: &RequestMediaObject) -> Result<HeaderMap, ServiceError> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.insert(
        ETAG,
        HeaderValue::try_from(format!("\"{}\"", object.sha256))
            .map_err(|_| ServiceError::internal("invalid media etag"))?,
    );
    Ok(headers)
}

fn matches_if_none_match(request_headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let tags = request_headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .flat_map(|value| list_elements(value.as_bytes()))
        .collect::<Vec<_>>();
    if tags == [b"*".as_slice()] {
        return true;
    }
    !tags.contains(&b"*".as_slice())
        && tags
            .iter()
            .any(|tag| tag.strip_prefix(b"W/").unwrap_or(tag) == etag.as_bytes())
}

fn list_elements(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut quoted = false;
    value
        .split(move |&byte| {
            quoted ^= byte == b'"';
            byte == b',' && !quoted
        })
        .map(<[u8]>::trim_ascii)
        .filter(|element| !element.is_empty())
}

fn media_response(
    storage: &MediaStorage,
    object: &RequestMediaObject,
    requested: RequestedRange,
    method: Method,
    permit: Option<OwnedSemaphorePermit>,
    cache_headers: HeaderMap,
    download_filename: Option<&str>,
) -> Result<Response, ServiceError> {
    let (status, range, content_range) = match requested {
        RequestedRange::Full if object.plaintext_bytes == 0 => (StatusCode::OK, None, None),
        RequestedRange::Full => (StatusCode::OK, Some(0..=object.plaintext_bytes - 1), None),
        RequestedRange::Partial(range) => (
            StatusCode::PARTIAL_CONTENT,
            Some(range.clone()),
            Some(format!(
                "bytes {}-{}/{}",
                range.start(),
                range.end(),
                object.plaintext_bytes
            )),
        ),
    };
    let length = range
        .as_ref()
        .map_or(0, |range| range.end() - range.start() + 1);
    let body = match range {
        Some(range) if method != Method::HEAD => {
            let stream = storage
                .read_range(object, range)
                .map_err(media_storage_error)?;
            #[expect(clippy::expect_used)]
            let permit =
                permit.expect("GET reads of nonempty media are admitted with a read permit");
            Body::from_stream(stream.map(move |bytes| {
                let _held = &permit;
                bytes
            }))
        }
        Some(_) | None => Body::empty(),
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let response_headers = response.headers_mut();
    response_headers.extend(cache_headers);
    response_headers.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&length.to_string())
            .map_err(|_| ServiceError::internal("invalid media content length"))?,
    );
    response_headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(&object.media_type)
            .map_err(|_| ServiceError::internal("invalid media content type"))?,
    );
    if let Some(content_range) = content_range {
        response_headers.insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&content_range)
                .map_err(|_| ServiceError::internal("invalid media content range"))?,
        );
    }
    if let Some(filename) = download_filename {
        response_headers.insert(
            CONTENT_DISPOSITION,
            HeaderValue::from_str(&content_disposition(filename))
                .map_err(|_| ServiceError::internal("invalid media content disposition"))?,
        );
    }
    Ok(response)
}

fn content_disposition(filename: &str) -> String {
    let fallback = filename
        .chars()
        .take(150)
        .map(|character| match character {
            ' '..='!' | '#'..='[' | ']'..='~' if character.is_ascii() => character,
            _ => '_',
        })
        .collect::<String>();
    let fallback = if fallback.trim().is_empty() {
        "download"
    } else {
        &fallback
    };
    let encoded = filename
        .as_bytes()
        .iter()
        .flat_map(|byte| {
            if byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'&'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
            {
                vec![char::from(*byte)]
            } else {
                format!("%{byte:02X}").chars().collect()
            }
        })
        .collect::<String>();
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests;
