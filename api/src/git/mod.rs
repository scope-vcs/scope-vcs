pub(crate) mod blocking;
pub(crate) mod command;
mod credentials;
pub(crate) mod http_backend;
mod native;
mod native_push;
mod receive_pack;
pub(crate) mod receive_protocol;
pub(crate) mod transfer;
pub(crate) mod upload;

pub(crate) use credentials::git_read_scope_user;

use crate::{config::*, error::ApiError, git::upload::*, state::AppState};
use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{Path, Query, Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, WWW_AUTHENTICATE},
    },
    response::{IntoResponse, Response},
};
use flate2::read::GzDecoder;
use scope_domain::views::ViewId;
use serde::Deserialize;
use std::{io::Read, time::Duration};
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
            match crate::vcs::git_bridge::pusher(&state, &headers, &org, &repo, &view).await {
                Ok(pusher) => native::receive_advertisement(state, pusher).await,
                Err(error) => git_error_response(error),
            }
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
            blocking::run(move || {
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
    match crate::vcs::git_bridge::pusher(&state, &headers, &org, &repo, &view).await {
        Ok(pusher) => native::receive(state, pusher, request).await,
        Err(error) => git_error_response(error),
    }
}

async fn spawn_git_work(
    work: impl Future<Output = Result<Response, ApiError>> + Send + 'static,
    failure: &'static str,
) -> Response {
    match tokio::spawn(work.in_current_span()).await {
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
    let view = match git_view(&view) {
        Ok(view) => view,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let read = match authorized_git_read(&state, &headers, &org, &repo_name, &view).await {
        Ok(read) => read,
        Err(error) => return git_error_response(error),
    };
    let permit = match state.runtime_budgets.admit_upload_pack().await {
        Ok(permit) => permit,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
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
    let decode_headers = headers.clone();
    let (body, permit) = match blocking::run(move || {
        decode_git_request_body(&decode_headers, body, MAX_UPLOAD_PACK_BYTES)
            .map(|body| (body, permit))
    })
    .await
    {
        Ok(body) => body,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };

    let protocol = GitProtocol::of(&headers);
    native::upload_pack(&state, read, &view, (body, protocol), permit).await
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
