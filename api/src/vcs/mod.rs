mod access;
pub(crate) mod compaction;
mod objects;
mod paths;
mod read;
mod storage;
mod write;

use crate::{error::ApiError, state::AppState};
use access::{NativeRepo, NativeWriter, read_access, write_access};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use scope_api_contract::routes;
use scope_domain::views::ViewId;
use serde::{Serialize, de::DeserializeOwned};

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
        .layer(DefaultBodyLimit::max(MAX_NATIVE_VCS_BODY_BYTES))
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

fn body<T: DeserializeOwned>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes)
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
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let repo = reader(&state, &headers, target).await?;
            read::open(&state, repo, body(&bytes)?).await
        }
        .await,
    )
}

async fn sync(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let repo = reader(&state, &headers, target).await?;
            read::sync(&state, repo, body(&bytes)?).await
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
            read::slab(&state, repo, &zone, &slab_id).await
        }
        .await,
    )
}

async fn objects(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond_frames(
        async {
            let repo = reader(&state, &headers, target).await?;
            read::objects(&state, repo, body(&bytes)?).await
        }
        .await,
    )
}

async fn prepare(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let writer = writer(&state, &headers, target).await?;
            write::prepare(&state, writer, body(&bytes)?).await
        }
        .await,
    )
}

async fn apply(
    State(state): State<AppState>,
    Path(target): RepoPath,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let writer = writer(&state, &headers, target).await?;
            write::apply(&state, writer, body(&bytes)?).await
        }
        .await,
    )
}
