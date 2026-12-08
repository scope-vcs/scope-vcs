mod access;
pub(crate) mod backfill;
pub(crate) mod compaction;
mod manifest_pages;
mod merge;
mod objects;
mod paths;
mod read;
mod rebuild;
mod storage;
pub(crate) mod web;
mod write;

use crate::{error::ApiError, http::request_limits, state::AppState};
use access::{NativeRepo, NativeWriter, read_access, write_access};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::TryStreamExt as _;
use scope_api_contract::routes;
use scope_domain::views::ViewId;
use serde::{Serialize, de::DeserializeOwned};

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
        .layer(middleware::from_fn(request_limits::enforce_default_timeout))
}

#[cfg(test)]
pub(crate) use read::SyncLimits;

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

async fn read_json_body<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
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
    serde_json::from_slice(&bytes)
        .map_err(|error| ApiError::bad_request(format!("invalid native VCS request: {error}")))
}

fn respond<T: Serialize>(result: Result<T, ApiError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => error.into_response(),
    }
}

fn respond_frames(result: Result<Vec<u8>, ApiError>) -> Response {
    match result {
        Ok(frames) => {
            let mut response = frames.into_response();
            response.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            response
        }
        Err(error) => error.into_response(),
    }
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
        async {
            let repo = reader(&state, &headers, (view, owner, repo)).await?;
            let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
            read::slab(&state, repo, &zone, &slab_id).await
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
        async {
            let repo = reader(&state, &headers, target).await?;
            let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            read::objects(&state, repo, request).await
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
            let request = read_json_body(&headers, body, MAX_NATIVE_VCS_BODY_BYTES).await?;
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
        let request = read_json_body(&headers, body, MAX_NATIVE_VCS_BODY_BYTES).await?;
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
