mod access;
pub(crate) mod backfill;
pub(crate) mod compaction;
pub(crate) mod git_bridge;
pub(crate) mod git_export;
pub(crate) mod github_export;
mod manifest_pages;
mod merge;
mod objects;
mod paths;
mod read;
mod rebuild;
mod redaction;
pub(crate) mod request_merge;
pub(crate) mod request_reads;
pub(crate) mod request_tree;
mod requests;
mod revisions;
#[cfg(any(test, feature = "local-dev"))]
pub(crate) mod seed;
mod storage;
pub(crate) mod web;
mod write;

use crate::{
    error::ApiError, http::request_limits, runtime_budgets::RuntimePermit, state::AppState,
};
use access::{NativeRepo, NativeWriter, read_access, request_write_access, write_access};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CONTENT_LENGTH, CONTENT_TYPE, VARY},
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{TryStreamExt as _, stream};
use scope_api_contract::routes;
use scope_domain::views::ViewId;
use scope_vcs::{
    OBJECT_FRAMES_CONTENT_TYPE, OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_HEADER,
    OBJECT_FRAMES_VERSION_V2, ObjectFrameEncoder, ObjectId, UPLOAD_CONTENT_TYPE, UploadRequest,
    VcsError, decode_upload, object_frames_header,
};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

const MAX_NATIVE_VCS_METADATA_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_NATIVE_VCS_BODY_BYTES: usize = 96 * 1024 * 1024;

type RepoPath = Path<(String, String, String)>;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::VCS_OPEN, post(open))
        .route(routes::VCS_SYNC, post(sync))
        .route(routes::VCS_PREPARE, post(prepare))
        .route(routes::VCS_APPLY, post(apply))
        .route(routes::VCS_SLAB, get(slab))
        .route(routes::VCS_OBJECTS, post(objects))
        .route(routes::VCS_MERGE, post(merge))
        .route(routes::VCS_REQUEST_REVISIONS, post(request_revision))
        .layer(middleware::from_fn(request_limits::enforce_default_timeout))
}

#[cfg(test)]
pub(crate) use read::SyncLimits;
pub(crate) use requests::{child_facts as stack_child_facts, current_policy};

pub(crate) async fn load_dependency_objects(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
    (zones, published_only): (&[scope_domain::views::ZoneId], bool),
    ids: &[ObjectId],
    max_bytes: u64,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
    let repo = storage::Incarnation {
        repo_id: incarnation.repository_id(),
        incarnation_id: incarnation.incarnation_id(),
    };
    storage::load_zone_objects(state, (repo, zones), ids, max_bytes, published_only).await
}

type ZoneSeqs = BTreeMap<scope_domain::views::ZoneId, u64>;

pub(crate) async fn merge_dependency_request(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
    config: &scope_domain::repo_config::RepoConfig,
    request: (&paths::ZoneOps, &ZoneSeqs, Option<&paths::ZoneOps>),
    onto: &ZoneSeqs,
) -> Result<merge::MergedOnto, ApiError> {
    let repo = NativeRepo::new(
        incarnation.repository_id().to_owned(),
        incarnation.incarnation_id().to_owned(),
        config.clone(),
        config.views().full(),
    );
    merge::merge_onto(state, &repo, request, onto).await
}

pub(crate) fn reject_native(
    record: &scope_domain::repository::RepoRecord,
    feature: &str,
) -> Result<(), crate::error::ApiError> {
    if record.vcs_backend == scope_domain::repository::VcsBackend::Native {
        return Err(crate::error::ApiError::conflict(format!(
            "{feature} is not available for native Scope VCS repositories yet"
        )));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn sync_for_tests(
    state: &AppState,
    bearer: &str,
    view: &str,
    owner: &str,
    repo: &str,
    request: scope_vcs::SyncRequest,
    limits: SyncLimits,
) -> Result<scope_vcs::SyncResponse, ApiError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        HeaderValue::from_str(bearer).unwrap(),
    );
    let view = target_view(state, view)?;
    let repo = read_access(state, &headers, owner, repo, &view).await?;
    read::sync_with_limits(state, repo, request, limits).await
}

#[cfg(test)]
pub(crate) async fn stage_without_commit_for_tests(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    blobs: std::collections::BTreeMap<
        scope_domain::views::ZoneId,
        std::collections::BTreeMap<scope_vcs::ObjectId, Vec<u8>>,
    >,
) -> Result<Vec<String>, ApiError> {
    let repo = storage::Incarnation {
        repo_id,
        incarnation_id,
    };
    let staged = storage::stage(state, repo, blobs).await?;
    Ok(staged
        .slabs
        .into_iter()
        .map(|slab| slab.object_key)
        .collect())
}

fn target_view(state: &AppState, view: &str) -> Result<ViewId, ApiError> {
    if !state.native_vcs_enabled {
        return Err(ApiError::not_found("not found"));
    }
    ViewId::parse(view).map_err(|_| ApiError::not_found(format!("view {view} not found")))
}

async fn reader(
    state: &AppState,
    headers: &HeaderMap,
    (view, owner, repo): (String, String, String),
) -> Result<NativeRepo, ApiError> {
    let view = target_view(state, &view)?;
    read_access(state, headers, &owner, &repo, &view).await
}

async fn writer(
    state: &AppState,
    headers: &HeaderMap,
    (view, owner, repo): (String, String, String),
) -> Result<NativeWriter, ApiError> {
    let view = target_view(state, &view)?;
    write_access(state, headers, &owner, &repo, &view).await
}

async fn read_body(headers: &HeaderMap, body: Body, max_bytes: usize) -> Result<Vec<u8>, ApiError> {
    if let Some(content_length) = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        && content_length > max_bytes as u64
    {
        return Err(ApiError::payload_too_large(format!(
            "native VCS request body exceeds {max_bytes} bytes"
        )));
    }
    let mut stream = body.into_data_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.try_next().await.map_err(|error| {
        ApiError::bad_request(format!("failed reading native VCS request body: {error}"))
    })? {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ApiError::payload_too_large(format!(
                "native VCS request body exceeds {max_bytes} bytes"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn read_json_body<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
    let bytes = read_body(headers, body, max_bytes).await?;
    serde_json::from_slice(&bytes)
        .map_err(|error| ApiError::bad_request(format!("invalid native VCS request: {error}")))
}

fn is_binary_upload(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(UPLOAD_CONTENT_TYPE))
}

async fn read_upload_body<T: UploadRequest + Send + 'static>(
    headers: &HeaderMap,
    body: Body,
) -> Result<T, ApiError> {
    let binary = is_binary_upload(headers);
    let bytes = read_body(headers, body, MAX_NATIVE_VCS_BODY_BYTES).await?;
    tokio::task::spawn_blocking(move || {
        if !binary {
            return serde_json::from_slice(&bytes).map_err(|error| {
                ApiError::bad_request(format!("invalid native VCS request: {error}"))
            });
        }
        decode_upload::<T>(
            &bytes,
            MAX_NATIVE_VCS_METADATA_BODY_BYTES,
            objects::MAX_UPLOAD_BYTES,
        )
        .map_err(|error| {
            if let VcsError::OutputLimitExceeded { limit } = error {
                ApiError::payload_too_large(format!(
                    "a native push can upload at most {limit} bytes"
                ))
            } else {
                ApiError::bad_request(format!("invalid native VCS request: {error}"))
            }
        })
    })
    .await
    .map_err(ApiError::internal)?
}

fn respond<T: Serialize>(result: Result<T, ApiError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => error.into_response(),
    }
}

fn frames_version(headers: &HeaderMap) -> u16 {
    match headers.get(OBJECT_FRAMES_VERSION_HEADER) {
        Some(value) if value.as_bytes() == b"2" => OBJECT_FRAMES_VERSION_V2,
        _ => OBJECT_FRAMES_VERSION,
    }
}

fn respond_frames(
    version: u16,
    result: Result<(BTreeMap<ObjectId, Vec<u8>>, RuntimePermit), ApiError>,
) -> Response {
    let (objects, permit) = match result {
        Ok(value) => value,
        Err(error) => return error.into_response(),
    };
    let header = match object_frames_header(version, objects.len()) {
        Ok(header) => Bytes::copy_from_slice(&header),
        Err(error) => return ApiError::internal(error).into_response(),
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, VcsError>>(4);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if tx.blocking_send(Ok(header)).is_err() {
            return;
        }
        let mut encoder = match ObjectFrameEncoder::new(version) {
            Ok(encoder) => encoder,
            Err(error) => {
                drop(tx.blocking_send(Err(error)));
                return;
            }
        };
        for (id, bytes) in objects {
            let frame = encoder.encode(&id, &bytes).map(Bytes::from);
            let failed = frame.is_err();
            if tx.blocking_send(frame).is_err() || failed {
                return;
            }
        }
    });
    let body = Body::from_stream(stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }));
    (
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static(OBJECT_FRAMES_CONTENT_TYPE),
            ),
            (VARY, HeaderValue::from_static(OBJECT_FRAMES_VERSION_HEADER)),
        ],
        body,
    )
        .into_response()
}

async fn open(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let repo = reader(&state, &headers, target).await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            read::open(&state, repo, request).await
        }
        .await,
    )
}

async fn sync(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let repo = reader(&state, &headers, target).await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            read::sync(&state, repo, request).await
        }
        .await,
    )
}

async fn slab(
    State(state): State<AppState>,
    Path((view, owner, repo, zone, slab_id)): Path<(String, String, String, String, String)>,
    headers: HeaderMap,
) -> Response {
    respond_frames(
        frames_version(&headers),
        async {
            let repo = reader(&state, &headers, (view, owner, repo)).await?;
            let permit = state.runtime_budgets.admit_native_vcs_read().await?;
            let objects = read::slab(&state, repo, &zone, &slab_id).await?;
            Ok((objects, permit))
        }
        .await,
    )
}

async fn objects(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond_frames(
        frames_version(&headers),
        async {
            let repo = reader(&state, &headers, target).await?;
            let permit = state.runtime_budgets.admit_native_vcs_read().await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            let objects = read::objects(&state, repo, request).await?;
            Ok((objects, permit))
        }
        .await,
    )
}

async fn prepare(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let writer = writer(&state, &headers, target).await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            write::prepare(&state, writer, request).await
        }
        .await,
    )
}

async fn apply(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let writer = writer(&state, &headers, target).await?;
            let _permit = state.runtime_budgets.admit_native_vcs_write().await?;
            let request = read_upload_body(&headers, body).await?;
            write::apply(&state, writer, request).await
        }
        .await,
    )
}

async fn merge(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        let writer = writer(&state, &headers, target).await?;
        let _permit = state.runtime_budgets.admit_native_vcs_write().await?;
        let request = read_upload_body(&headers, body).await?;
        merge::merge(&state, writer, request).await
    }
    .await;
    match result {
        Ok(merge::MergeOutcome::Landed(response)) => Json(response).into_response(),
        Ok(merge::MergeOutcome::Conflicted(response)) => {
            (StatusCode::CONFLICT, Json(response)).into_response()
        }
        Err(error) => error.into_response(),
    }
}

async fn request_revision(
    State(state): State<AppState>,
    Path((view, owner, repo, request_id)): Path<(String, String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let view = target_view(&state, &view)?;
            let author =
                request_write_access(&state, &headers, (&owner, &repo, &view), &request_id).await?;
            let _permit = state.runtime_budgets.admit_native_vcs_write().await?;
            let request = read_upload_body(&headers, body).await?;
            requests::upload_revision(
                &state,
                author,
                (request, None, true),
                crate::auth::scope::caller_event_source(&headers),
            )
            .await
        }
        .await,
    )
}
