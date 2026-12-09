mod ranges;

use crate::{
    auth::viewer::Viewer,
    http::requests::{repo_metadata_and_access, visible_request},
    state::AppState,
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
use ranges::{RequestedRange, requested_range};
use scope_api_contract::RequestAttachmentPartReceiptResponse;
use scope_domain::requests::attachments::RequestMediaObject;
use scope_media_storage::{
    MAX_CHUNK_BYTES, MEDIA_PUT_TIMEOUT, MediaStorage, MediaStorageError, MediaStorageErrorKind,
    WriteAttempt,
};
use scope_postgres::{
    db::{
        AttachmentUploadSession, RequestMediaObjectTarget, ReserveUploadPartResult, StorePartResult,
    },
    error::{PostgresError, PostgresErrorKind},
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

const CACHE_CONTROL_IMMUTABLE: &str = "private, max-age=31536000, immutable, no-transform";
const CACHE_CONTROL_REVALIDATE: &str = "private, no-cache, no-transform";
const CACHE_CONTROL_NO_STORE: &str = "private, no-store";

type OriginalPath = (String, String, String, String);
type DerivativePath = (String, String, String, String, String);

#[derive(Deserialize)]
pub(crate) struct MediaCacheKeyQuery {
    k: Option<String>,
}

pub(crate) async fn put_upload_part(
    State(state): State<AppState>,
    Path((upload_id, part_number)): Path<(String, u32)>,
    request: axum::extract::Request,
) -> Result<Json<RequestAttachmentPartReceiptResponse>, ServiceError> {
    let claims =
        state
            .media_tokens
            .verify_upload_grant(request.headers(), &upload_id, unix_now()?)?;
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
        &state.media_upload_slots,
        UPLOAD_ADMISSION_WAIT,
        "media upload capacity is busy; retry the part",
    )
    .await?;
    let part_bytes = buffer_upload_body(request).await?;
    let attempt = WriteAttempt::new(&claims.attachment_id, "original", &claims.upload_id)
        .map_err(media_storage_error)?;
    let planned = state
        .media_storage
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
    if let Err(error) = state.media_storage.write_part(&reserved, part_bytes).await {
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
                .media_storage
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

pub(crate) async fn get_original(
    State(state): State<AppState>,
    Path((owner, repo, request_id, attachment_id)): Path<OriginalPath>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    no_store_on_error(
        serve_media_read(
            &state,
            MediaReadTarget {
                owner: &owner,
                repo_name: &repo,
                request_id: &request_id,
                attachment_id: &attachment_id,
                derivative_id: None,
                cache_key: None,
            },
            &headers,
            method,
        )
        .await,
    )
}

pub(crate) async fn get_derivative(
    State(state): State<AppState>,
    Path((owner, repo, request_id, attachment_id, derivative_id)): Path<DerivativePath>,
    Query(query): Query<MediaCacheKeyQuery>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    no_store_on_error(
        serve_media_read(
            &state,
            MediaReadTarget {
                owner: &owner,
                repo_name: &repo,
                request_id: &request_id,
                attachment_id: &attachment_id,
                derivative_id: Some(&derivative_id),
                cache_key: query.k.as_deref(),
            },
            &headers,
            method,
        )
        .await,
    )
}

struct MediaReadTarget<'a> {
    owner: &'a str,
    repo_name: &'a str,
    request_id: &'a str,
    attachment_id: &'a str,
    derivative_id: Option<&'a str>,
    cache_key: Option<&'a str>,
}

enum MediaReadError {
    Api(crate::error::ApiError),
    Service(ServiceError),
}

impl From<crate::error::ApiError> for MediaReadError {
    fn from(error: crate::error::ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<ServiceError> for MediaReadError {
    fn from(error: ServiceError) -> Self {
        Self::Service(error)
    }
}

async fn serve_media_read(
    state: &AppState,
    target: MediaReadTarget<'_>,
    headers: &HeaderMap,
    method: Method,
) -> Result<Response, MediaReadError> {
    let viewer = Viewer::resolve(state, headers).await?;
    let (repo, viewer_user_id) =
        repo_metadata_and_access(state, &viewer, target.owner, target.repo_name).await?;
    visible_request(state, &repo, viewer_user_id.as_deref(), target.request_id).await?;

    if target.derivative_id.is_some()
        && let Some(provided_key) = target.cache_key
        && !state
            .media_tokens
            .verify_media_cache_key(viewer_user_id.as_deref(), provided_key)
    {
        return Err(media_not_found().into());
    }

    let db_target = match target.derivative_id {
        Some(id) => RequestMediaObjectTarget::Derivative(id),
        None => RequestMediaObjectTarget::Original,
    };
    let (attachment, object) = state
        .metadata
        .media()
        .request_attachment_media_for_viewer(
            target.request_id,
            target.attachment_id,
            viewer_user_id.as_deref(),
            db_target,
        )
        .await
        .map_err(media_metadata_error)?
        .filter(|(attachment, _)| attachment.repository_id == repo.record.id)
        .ok_or_else(media_not_found)?;
    let object = object.ok_or_else(media_not_found)?;

    let cache_control = match (target.derivative_id, target.cache_key) {
        (Some(_), Some(_)) => CACHE_CONTROL_IMMUTABLE,
        (Some(_), None) => CACHE_CONTROL_REVALIDATE,
        (None, _) => CACHE_CONTROL_NO_STORE,
    };
    let original_filename = target
        .derivative_id
        .is_none()
        .then_some(attachment.filename);
    Ok(respond_with_object(
        &state.media_storage,
        &state.media_read_slots,
        &object,
        headers,
        method,
        cache_headers(&object, cache_control)?,
        original_filename.as_deref(),
    )
    .await?)
}

fn no_store_on_error(result: Result<Response, MediaReadError>) -> Response {
    match result {
        Ok(response) => response,
        Err(error) => {
            let mut response = match error {
                MediaReadError::Api(error) => error.into_response(),
                MediaReadError::Service(error) => error.into_response(),
            };
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
    }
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

fn cache_headers(
    object: &RequestMediaObject,
    cache_control: &'static str,
) -> Result<HeaderMap, ServiceError> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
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

fn media_not_found() -> ServiceError {
    ServiceError::not_found("media object not found")
}

fn media_metadata_error(error: PostgresError) -> ServiceError {
    if error.kind == PostgresErrorKind::NotFound {
        media_not_found()
    } else {
        ServiceError::from(error)
    }
}

fn media_storage_error(error: MediaStorageError) -> ServiceError {
    match error.kind {
        MediaStorageErrorKind::CapacityExhausted => ServiceError::too_many_requests(error.message),
        MediaStorageErrorKind::InvalidInput => ServiceError::bad_request(error.message),
        MediaStorageErrorKind::NotFound => media_not_found(),
        MediaStorageErrorKind::ServiceUnavailable => ServiceError::unavailable(error.message),
        MediaStorageErrorKind::Integrity | MediaStorageErrorKind::Internal => {
            ServiceError::internal(error.message)
        }
    }
}

#[cfg(test)]
mod tests;
