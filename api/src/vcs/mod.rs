mod access;
mod archive;
pub(crate) mod compaction;
pub(crate) mod git_bridge;
pub(crate) mod git_export;
pub(crate) mod github_export;
pub(crate) mod github_sync;
pub(crate) mod keyed_locks;
mod manifest_pages;
mod merge;
mod objects;
mod read;
mod rebuild;
mod release_start;
pub(crate) mod replacement;
pub(crate) mod request_merge;
pub(crate) mod request_reads;
mod requests;
mod revisions;
pub(crate) mod rotation;
#[cfg(any(test, feature = "local-dev"))]
pub(crate) mod seed;
mod slab_reads;
mod storage;
mod view_files;
pub(crate) mod web;
mod write;

use crate::{
    downloads::{Download, DownloadClient, DownloadWriter},
    error::ApiError,
    http::request_limits,
    runtime_budgets::RuntimePermit,
    state::AppState,
};
pub(crate) use access::NativeRepo;
use access::{
    NativeWriter, read_access, read_access_for_user, request_write_access, viewer_user_id,
    write_access,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{
        HeaderMap, HeaderValue,
        header::{CONTENT_LENGTH, CONTENT_TYPE, VARY},
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::TryStreamExt as _;
pub(crate) use rebuild::{apply_visibility, repo_rebuild_lock, visibility_changes};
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
type LoadedObjects = (BTreeMap<ObjectId, Vec<u8>>, RuntimePermit, Download);

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(routes::VCS_OPEN, post(open))
        .route(routes::VCS_SYNC, post(sync))
        .route(routes::VCS_PREPARE, post(prepare))
        .route(routes::VCS_APPLY, post(apply))
        .route(routes::VCS_SLAB, get(slab))
        .route(routes::VCS_OBJECTS, post(objects))
        .route(routes::VCS_REQUEST_REVISIONS, post(request_revision))
        .layer(middleware::from_fn(request_limits::enforce_default_timeout))
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static SYNC_PAGE_SIZE: usize;
    pub(crate) static AFTER_CHECKOUT_SNAPSHOT: std::cell::Cell<Option<futures_util::future::BoxFuture<'static, ()>>>;
    pub(crate) static AFTER_VIEW_FILES_LOOKUP: std::cell::Cell<Option<futures_util::future::BoxFuture<'static, ()>>>;
    pub(crate) static AFTER_ANCHOR_READS: std::cell::Cell<Option<futures_util::future::BoxFuture<'static, ()>>>;
}

pub(crate) use git_export::{BlobPacks, GIT_EXPORT_DIR, MainTrees, TipIndex};
pub(crate) use merge::{MainMerge, merge_onto_main};
pub(crate) use objects::MAX_UPLOAD_BYTES;
pub(crate) use requests::{child_facts as stack_child_facts, current_policy};
pub(crate) use slab_reads::SlabReads;
pub(crate) use view_files::{StoredJson, ViewFiles};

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
    storage::load_zone_objects(
        state,
        (repo, zones),
        ids,
        max_bytes,
        published_only,
        storage::SlabRead::Sparse,
    )
    .await
}

type ZoneSeqs = BTreeMap<scope_domain::views::ZoneId, u64>;

pub(crate) async fn merge_dependency_request(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
    config: &scope_domain::repo_config::RepoConfig,
    request: (&write::ZoneOps, &ZoneSeqs, Option<&write::ZoneOps>),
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

fn target_view(view: &str) -> Result<ViewId, ApiError> {
    ViewId::parse(view).map_err(|_| ApiError::not_found(format!("view {view} not found")))
}

async fn reader(
    state: &AppState,
    headers: &HeaderMap,
    (view, owner, repo): (String, String, String),
) -> Result<NativeRepo, ApiError> {
    let view = target_view(&view)?;
    read_access(state, headers, &owner, &repo, &view).await
}

async fn writer(
    state: &AppState,
    headers: &HeaderMap,
    (view, owner, repo): (String, String, String),
) -> Result<NativeWriter, ApiError> {
    let view = target_view(&view)?;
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
    state: &AppState,
    version: u16,
    result: Result<LoadedObjects, ApiError>,
) -> Response {
    let (objects, permit, download) = match result {
        Ok(value) => value,
        Err(error) => return error.into_response(),
    };
    let (writer, unsent) = download.open(&state.data_dir);
    tokio::task::spawn_blocking(move || {
        let written = write_frames(version, objects, &writer);
        drop(permit);
        writer.finish(written);
    });
    (
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static(OBJECT_FRAMES_CONTENT_TYPE),
            ),
            (VARY, HeaderValue::from_static(OBJECT_FRAMES_VERSION_HEADER)),
        ],
        Body::from_stream(unsent),
    )
        .into_response()
}

fn write_frames(
    version: u16,
    objects: BTreeMap<ObjectId, Vec<u8>>,
    writer: &DownloadWriter,
) -> std::io::Result<()> {
    let header = object_frames_header(version, objects.len()).map_err(std::io::Error::other)?;
    writer.write(&header)?;
    let mut encoder = ObjectFrameEncoder::new(version).map_err(std::io::Error::other)?;
    for (id, bytes) in objects {
        let frame = encoder.encode(&id, &bytes).map_err(std::io::Error::other)?;
        writer.write(&frame)?;
    }
    Ok(())
}

async fn download_reader(
    state: &AppState,
    headers: &HeaderMap,
    (view, owner, repo): (String, String, String),
) -> Result<(NativeRepo, Download), ApiError> {
    let view = target_view(&view)?;
    let viewer = viewer_user_id(state, headers).await?;
    let repo = read_access_for_user(state, viewer.as_deref(), &owner, &repo, &view).await?;
    let client = DownloadClient::of(viewer.as_deref(), headers);
    Ok((repo, state.runtime_budgets.admit_download(client).await?))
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
        &state,
        frames_version(&headers),
        async {
            let (repo, download) = download_reader(&state, &headers, (view, owner, repo)).await?;
            let permit = state.runtime_budgets.admit_native_vcs_read().await?;
            let objects = read::slab(&state, repo, &zone, &slab_id).await?;
            Ok((objects, permit, download))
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
        &state,
        frames_version(&headers),
        async {
            let (repo, download) = download_reader(&state, &headers, target).await?;
            let request =
                read_json_body(&headers, body, MAX_NATIVE_VCS_METADATA_BODY_BYTES).await?;
            let permit = state.runtime_budgets.admit_native_vcs_read().await?;
            let objects = read::objects(&state, repo, request).await?;
            Ok((objects, permit, download))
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
            let _permit = state
                .runtime_budgets
                .admit_push(&writer.repo.repo_id, &writer.author_id)
                .await?;
            let request = read_upload_body(&headers, body).await?;
            write::apply(&state, writer, request).await
        }
        .await,
    )
}

async fn request_revision(
    State(state): State<AppState>,
    Path((view, owner, repo, request_id)): Path<(String, String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    respond(
        async {
            let view = target_view(&view)?;
            let author =
                request_write_access(&state, &headers, (&owner, &repo, &view), &request_id).await?;
            let _permit = state
                .runtime_budgets
                .admit_push(&author.repo.repo_id, &author.author_id)
                .await?;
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
