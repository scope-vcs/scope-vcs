pub(crate) mod command;
pub(crate) mod fetch_timing;
pub(crate) mod github_main;
pub(crate) mod http_backend;
mod native;
mod native_push;
pub(crate) mod upload;

use crate::{
    auth::scope::require_scope_user, config::*, downloads::DownloadClient, error::ApiError,
    git::upload::*, persistence::unix_now, state::AppState,
};
use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{Path, Query, Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, WWW_AUTHENTICATE},
    },
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use flate2::read::GzDecoder;
use futures_util::{Stream, StreamExt as _};
use scope_domain::account::UserAccount;
use scope_domain::views::ViewId;
use scope_git_process::ProcessLimits;
use serde::Deserialize;
use std::{io::Read, time::Duration};
use tokio::time::Instant;
use tracing::Instrument as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitRequestEncoding {
    Identity,
    Gzip,
}

fn git_request_encoding(headers: &HeaderMap) -> Result<GitRequestEncoding, ApiError> {
    let mut encodings = headers.get_all(CONTENT_ENCODING).iter();
    let Some(encoding) = encodings.next() else {
        return Ok(GitRequestEncoding::Identity);
    };
    if encodings.next().is_some() {
        return Err(ApiError::bad_request(
            "multiple Git content-encoding headers are unsupported",
        ));
    }
    let encoding = encoding
        .to_str()
        .map_err(|_| ApiError::bad_request("invalid Git content-encoding header"))?
        .trim();
    if encoding.is_empty() || encoding.eq_ignore_ascii_case("identity") {
        return Ok(GitRequestEncoding::Identity);
    }
    if encoding.eq_ignore_ascii_case("gzip") {
        return Ok(GitRequestEncoding::Gzip);
    }
    Err(ApiError::bad_request(format!(
        "unsupported Git content-encoding {encoding}"
    )))
}

#[derive(Debug, Deserialize)]
pub(crate) struct GitInfoRefsQuery {
    pub(crate) service: Option<String>,
}

fn git_view(view: &str) -> Result<ViewId, ApiError> {
    ViewId::parse(view).map_err(|_| ApiError::not_found(format!("Git view {view} not found")))
}

pub(crate) fn git_error_response(error: ApiError) -> Response {
    if error.status() == StatusCode::UNAUTHORIZED {
        let mut response = error.into_response();
        response.headers_mut().insert(
            WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"Scope Git\""),
        );
        return response;
    }
    error.into_response()
}

pub(crate) async fn git_info_refs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((view, org, repo)): Path<(String, String, String)>,
    Query(query): Query<GitInfoRefsQuery>,
) -> Response {
    let view = match git_view(&view) {
        Ok(view) => view,
        Err(error) => return git_error_response(error),
    };
    match query.service.as_deref() {
        Some(GIT_RECEIVE_PACK) => {
            fetch_timing::trace_push(&headers, "list", async {
                match crate::vcs::git_bridge::pusher(&state, &headers, &org, &repo, &view).await {
                    Ok(pusher) => native::receive_advertisement(state, pusher).await,
                    Err(error) => git_error_response(error),
                }
            })
            .await
        }
        Some(GIT_UPLOAD_PACK) => {
            let protocol = GitProtocol::of(&headers);
            if protocol == GitProtocol::V2 {
                return git_v2_capabilities(&state, &headers, &org, &repo, &view).await;
            }
            let permit = match state.runtime_budgets.admit_upload_pack().await {
                Ok(permit) => permit,
                Err(error) => return git_advertisement_error(error.into_public_message()),
            };
            match authorized_git_read(&state, &headers, &org, &repo, &view).await {
                Ok(read) => {
                    native::upload_advertisement(&state, read, &view, protocol, permit).await
                }
                Err(error) if error.status() == StatusCode::UNAUTHORIZED => {
                    git_error_response(error)
                }
                Err(error) => git_advertisement_error(error.into_public_message()),
            }
        }
        Some(service) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!("unsupported Git service {service}")
            })),
        )
            .into_response(),
        None => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "missing Git service"
            })),
        )
            .into_response(),
    }
}

async fn git_v2_capabilities(
    state: &AppState,
    headers: &HeaderMap,
    org: &str,
    repo: &str,
    view: &ViewId,
) -> Response {
    match authorized_git_read(state, headers, org, repo, view).await {
        Ok(_) => {}
        Err(error) if error.status() == StatusCode::UNAUTHORIZED => {
            return git_error_response(error);
        }
        Err(error) => return git_advertisement_error(error.into_public_message()),
    }
    let capabilities = match upload::cached_v2_capabilities() {
        Some(capabilities) => Ok(capabilities),
        None => {
            let permit = match state.runtime_budgets.admit_upload_pack().await {
                Ok(permit) => permit,
                Err(error) => return git_advertisement_error(error.into_public_message()),
            };
            let timeout = state.runtime_budgets.git_command_timeout();
            run_blocking(move || {
                let _permit = permit;
                upload::v2_capabilities(timeout)
            })
            .await
        }
    };
    match capabilities {
        Ok(capabilities) => {
            git_response("application/x-git-upload-pack-advertisement", capabilities)
        }
        Err(error) => git_advertisement_error(error.into_public_message()),
    }
}

pub(crate) async fn git_receive_pack(
    State(state): State<AppState>,
    Path((view, org, repo)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    let view = match git_view(&view) {
        Ok(view) => view,
        Err(error) => return git_error_response(error),
    };
    let headers = request.headers().clone();
    fetch_timing::trace_push(&headers, "push", async {
        match crate::vcs::git_bridge::pusher(&state, &headers, &org, &repo, &view).await {
            Ok(pusher) => native::receive(state, pusher, request).await,
            Err(error) => git_error_response(error),
        }
    })
    .await
}

async fn spawn_git_work(
    work: impl Future<Output = Result<Response, ApiError>> + Send + 'static,
    failure: &'static str,
) -> Response {
    match tokio::spawn(fetch_timing::inherit(work).in_current_span()).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => git_error_response(error),
        Err(error) => git_error_response(ApiError::internal_message(format!("{failure}: {error}"))),
    }
}

const RECEIVE_PACK_PROBE_BODY: &[u8] = b"0000";

enum ReceivePackProbe {
    Answered(Response),
    Upload(Request),
}

async fn answer_receive_pack_probe(request: Request, deadline: Duration) -> ReceivePackProbe {
    let probe_length = request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "4");
    if !probe_length || request.headers().contains_key(CONTENT_ENCODING) {
        return ReceivePackProbe::Upload(request);
    }
    let (parts, body) = request.into_parts();
    let Ok(read) =
        tokio::time::timeout(deadline, to_bytes(body, RECEIVE_PACK_PROBE_BODY.len())).await
    else {
        return ReceivePackProbe::Answered(git_error_response(
            ApiError::infrastructure_unavailable("git request upload timed out"),
        ));
    };
    match read {
        Ok(bytes) if bytes.as_ref() == RECEIVE_PACK_PROBE_BODY => ReceivePackProbe::Answered(
            git_response("application/x-git-receive-pack-result", Vec::new()),
        ),
        Ok(bytes) => ReceivePackProbe::Upload(Request::from_parts(parts, Body::from(bytes))),
        Err(error) => ReceivePackProbe::Answered(git_error_response(ApiError::bad_request(
            format!("invalid Git receive-pack body: {error}"),
        ))),
    }
}

pub(crate) async fn git_upload_pack_rpc(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((view, org, repo_name)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    fetch_timing::trace(
        &headers,
        upload_pack_rpc(state, &headers, (view, org, repo_name), request),
    )
    .await
}

async fn upload_pack_rpc(
    state: AppState,
    headers: &HeaderMap,
    (view, org, repo_name): (String, String, String),
    request: Request,
) -> Response {
    let view = match git_view(&view) {
        Ok(view) => view,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let read = match authorized_git_read(&state, headers, &org, &repo_name, &view).await {
        Ok(read) => read,
        Err(error) => return git_error_response(error),
    };
    fetch_timing::phase(fetch_timing::Phase::Admission);
    let client = DownloadClient::of(read.viewer_user_id.as_deref(), headers);
    let download = match state.runtime_budgets.admit_download(client).await {
        Ok(download) => download,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let permit = match state.runtime_budgets.admit_upload_pack().await {
        Ok(permit) => permit,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    fetch_timing::phase(fetch_timing::Phase::Request);
    let body = match tokio::time::timeout(
        state.runtime_budgets.git_command_timeout(),
        to_bytes(request.into_body(), MAX_UPLOAD_PACK_BYTES),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => {
            return git_upload_pack_error(format!("git upload-pack body is too large: {error}"));
        }
        Err(_) => return git_upload_pack_error("Git upload-pack body read timed out; retry fetch"),
    };
    fetch_timing::wire_bytes(body.len());
    let decode_headers = headers.clone();
    let (body, permit) = match run_blocking(move || {
        decode_git_request_body(&decode_headers, body, MAX_UPLOAD_PACK_BYTES)
            .map(|body| (body, permit))
    })
    .await
    {
        Ok(body) => body,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };

    let protocol = GitProtocol::of(headers);
    native::upload_pack(&state, read, &view, (body, protocol), (permit, download)).await
}

pub(crate) fn decode_git_request_body(
    headers: &HeaderMap,
    body: Bytes,
    max_bytes: usize,
) -> Result<Vec<u8>, ApiError> {
    if git_request_encoding(headers)? == GitRequestEncoding::Identity {
        return Ok(body.to_vec());
    }

    let mut decoded = Vec::new();
    GzDecoder::new(body.as_ref())
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut decoded)
        .map_err(|error| {
            ApiError::bad_request(format!("invalid gzip Git request body: {error}"))
        })?;
    if decoded.len() > max_bytes {
        return Err(ApiError::payload_too_large(
            "git request body is too large after decompression",
        ));
    }
    Ok(decoded)
}

struct ReceivePackBody {
    body: Body,
    content_length: Option<u64>,
    content_type: Option<String>,
}

impl ReceivePackBody {
    fn of(request: Request) -> Result<Self, ApiError> {
        let headers = request.headers();
        if git_request_encoding(headers)? == GitRequestEncoding::Gzip {
            return Err(ApiError::bad_request(
                "gzip-encoded git receive-pack bodies are unsupported",
            ));
        }
        let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let content_length = header(CONTENT_LENGTH).and_then(|value| value.trim().parse().ok());
        let content_type = header(CONTENT_TYPE).map(str::to_string);
        Ok(Self {
            body: request.into_body(),
            content_length,
            content_type,
        })
    }
}

pub(crate) async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let span = tracing::Span::current();
    tokio::task::spawn_blocking(move || span.in_scope(work))
        .await
        .map_err(|error| {
            ApiError::internal_message(format!("Git blocking operation failed: {error}"))
        })?
}

pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Handle::current().block_on(future)
}

pub(crate) async fn git_read_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserAccount, ApiError> {
    let Some(value) = headers.get(AUTHORIZATION) else {
        return Err(ApiError::unauthorized("Git credentials required"));
    };
    let value = value
        .to_str()
        .map_err(|_| ApiError::unauthorized("invalid authorization header"))?;

    if let Some(encoded) = value.strip_prefix("Basic ") {
        let (username, password) = basic_auth_parts(encoded)?;
        let token = password.trim();
        if username.trim() != "scope" || !token.starts_with(CLI_SESSION_TOKEN_PREFIX) {
            return Err(invalid_git_credentials());
        }
        return state
            .cli_auth()
            .verify_session_token(token, unix_now()?)
            .await
            .map_err(git_credential_error);
    }

    require_scope_user(state, headers)
        .await
        .map_err(git_credential_error)
}

fn basic_auth_parts(encoded: &str) -> Result<(String, String), ApiError> {
    let decoded = BASE64
        .decode(encoded.trim())
        .map_err(|_| ApiError::unauthorized("invalid basic authorization"))?;
    let decoded = String::from_utf8(decoded)
        .map_err(|_| ApiError::unauthorized("invalid basic authorization"))?;
    let (username, password) = decoded.split_once(':').unwrap_or((decoded.as_str(), ""));
    Ok((username.to_string(), password.to_string()))
}

fn invalid_git_credentials() -> ApiError {
    ApiError::unauthorized("invalid Git credentials")
}

fn git_credential_error(error: ApiError) -> ApiError {
    if error.status() == StatusCode::UNAUTHORIZED {
        invalid_git_credentials()
    } else {
        error
    }
}

pub(crate) const MAX_TRANSFER_MEMORY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct GitTransferLimits {
    pub(crate) idle: Duration,
    pub(crate) pack_processing: Duration,
    pub(crate) total: Duration,
}

impl GitTransferLimits {
    pub(crate) fn streaming_process(self) -> ProcessLimits {
        ProcessLimits::new(self.total)
            .with_stdout_idle_timeout(self.idle)
            .with_max_memory_bytes(MAX_TRANSFER_MEMORY_BYTES)
    }

    pub(crate) fn start(self) -> GitTransferClock {
        GitTransferClock {
            idle: self.idle,
            pack_processing: self.pack_processing,
            deadline: Instant::now() + self.total,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GitTransferClock {
    idle: Duration,
    pack_processing: Duration,
    deadline: Instant,
}

impl GitTransferClock {
    pub(crate) fn deadline(self) -> Instant {
        self.deadline
    }

    pub(crate) fn idle_deadline(self) -> Instant {
        (Instant::now() + self.idle).min(self.deadline)
    }

    pub(crate) fn pack_processing_deadline(self) -> Instant {
        (Instant::now() + self.pack_processing).min(self.deadline)
    }

    pub(crate) async fn next_upload_chunk<S>(
        self,
        chunks: &mut S,
    ) -> Result<Option<S::Item>, ApiError>
    where
        S: Stream + Unpin,
    {
        let idle_deadline = Instant::now() + self.idle;
        tokio::time::timeout_at(idle_deadline.min(self.deadline), chunks.next())
            .await
            .map_err(|_| {
                ApiError::infrastructure_unavailable(if idle_deadline < self.deadline {
                    "git request upload stalled"
                } else {
                    "git request upload timed out"
                })
            })
    }
}
