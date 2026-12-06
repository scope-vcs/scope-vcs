mod access;
mod merge;
mod objects;
mod paths;
mod read;
mod storage;
mod write;

use crate::{error::ApiError, state::AppState};
use access::{WriteKind, read_access, write_access};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use scope_api_contract::routes;
use scope_domain::views::ViewId;
use scope_vcs::{ApplyMode, ApplyRequest};
use serde::{Serialize, de::DeserializeOwned};

const MAX_NATIVE_VCS_BODY_BYTES: usize = 96 * 1024 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::VCS_OPEN, post(open))
        .route(routes::VCS_SYNC, post(sync))
        .route(routes::VCS_PREPARE, post(prepare))
        .route(routes::VCS_APPLY, post(apply))
        .route(routes::VCS_SLAB, get(slab))
        .route(routes::VCS_MERGE, post(merge))
        .layer(DefaultBodyLimit::max(MAX_NATIVE_VCS_BODY_BYTES))
}

struct Target {
    view: ViewId,
    owner: String,
    repo: String,
}

fn target(state: &AppState, view: &str, owner: String, repo: String) -> Result<Target, ApiError> {
    if !state.native_vcs_enabled {
        return Err(ApiError::not_found("not found"));
    }
    let view =
        ViewId::parse(view).map_err(|_| ApiError::not_found(format!("view {view} not found")))?;
    Ok(Target { view, owner, repo })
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

async fn open(
    State(state): State<AppState>,
    Path((view, owner, repo)): Path<(String, String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let target = target(&state, &view, owner, repo)?;
            let repo =
                read_access(&state, &headers, &target.owner, &target.repo, &target.view).await?;
            read::open(&state, repo, body(&bytes)?).await
        }
        .await,
    )
}

async fn sync(
    State(state): State<AppState>,
    Path((view, owner, repo)): Path<(String, String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let target = target(&state, &view, owner, repo)?;
            let repo =
                read_access(&state, &headers, &target.owner, &target.repo, &target.view).await?;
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
    respond(
        async {
            let target = target(&state, &view, owner, repo)?;
            let repo =
                read_access(&state, &headers, &target.owner, &target.repo, &target.view).await?;
            read::slab(&state, repo, &zone, &slab_id).await
        }
        .await,
    )
}

async fn prepare(
    State(state): State<AppState>,
    Path((view, owner, repo)): Path<(String, String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let target = target(&state, &view, owner, repo)?;
            let writer = write_access(
                &state,
                &headers,
                &target.owner,
                &target.repo,
                &target.view,
                WriteKind::Prepare,
            )
            .await?;
            write::prepare(&state, writer, body(&bytes)?).await
        }
        .await,
    )
}

async fn apply(
    State(state): State<AppState>,
    Path((view, owner, repo)): Path<(String, String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    respond(
        async {
            let target = target(&state, &view, owner, repo)?;
            let writer = write_access(
                &state,
                &headers,
                &target.owner,
                &target.repo,
                &target.view,
                WriteKind::Prepare,
            )
            .await?;
            let request: ApplyRequest = body(&bytes)?;
            writer.require(match request.mode {
                ApplyMode::Main => WriteKind::Main,
                ApplyMode::Request { .. } => WriteKind::Request,
            })?;
            write::apply(&state, writer, request).await
        }
        .await,
    )
}

async fn merge(
    State(state): State<AppState>,
    Path((view, owner, repo)): Path<(String, String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let result = async {
        let target = target(&state, &view, owner, repo)?;
        let writer = write_access(
            &state,
            &headers,
            &target.owner,
            &target.repo,
            &target.view,
            WriteKind::Main,
        )
        .await?;
        merge::merge(&state, writer, body(&bytes)?).await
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
