pub(crate) mod batch_reader;
pub(crate) mod blocking;
pub(crate) mod cache;
pub(crate) mod check_commit;
pub(crate) mod command;
pub(crate) mod content;
mod credentials;
pub(crate) mod http_backend;
pub(crate) mod import;
mod native;
mod native_push;
pub(crate) mod pool_install;
pub(crate) mod pool_pack;
pub(crate) mod projection_repo;
mod receive_pack;
pub(crate) mod receive_protocol;
pub(crate) mod repository_engine;
pub(crate) mod repository_git;
pub(crate) mod request_commit;
pub(crate) mod request_merge_tree;
pub(crate) mod request_ref_view_safety;
pub(crate) mod request_refs;
pub(crate) mod restore;
pub(crate) mod staging;
pub(crate) mod storage;
#[cfg(test)]
pub(crate) mod test_repo;
pub(crate) mod transfer;
pub(crate) mod upload;

pub(crate) use credentials::*;

use crate::{
    config::*,
    error::ApiError,
    git::{http_backend::*, upload::*},
    state::AppState,
    use_cases::git_receive::{self, ReceivePackAccess, ReceivePreparation, RequestRefSeeding},
};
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
use receive_protocol::{advertise_additional_refs, read_receive_pack_commands};
use scope_domain::{repository::VcsBackend, requests::GitFetchAsk, views::ViewId};
use serde::Deserialize;
use std::{
    io::Read,
    ops::Deref,
    path::{Path as FsPath, PathBuf},
    time::{Duration, Instant},
};
use tracing::Instrument as _;

struct TemporaryRepository(PathBuf);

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

impl Deref for TemporaryRepository {
    type Target = FsPath;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TemporaryRepository {
    fn drop(&mut self) {
        let path = self.0.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || {
                crate::git::storage::discard_dir(&path);
            });
        } else {
            crate::git::storage::discard_dir(&path);
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct GitInfoRefsQuery {
    pub(crate) service: Option<String>,
}

fn git_view(view: &str) -> Result<ViewId, ApiError> {
    ViewId::parse(view).map_err(|_| ApiError::not_found(format!("Git view {view} not found")))
}

const PUSH_INTENT_HEADER: &str = "x-scope-push-intent";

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
                Ok(Some(pusher)) => return native::receive_advertisement(state, pusher).await,
                Ok(None) => {}
                Err(error) => return git_error_response(error),
            }
            let access = match receive_pack_access(&state, &headers, &org, &repo, &view).await {
                Ok(access) => access,
                Err(error) => return git_error_response(error),
            };
            let permit = match state.runtime_budgets.admit_receive_pack().await {
                Ok(permit) => permit,
                Err(error) => return git_error_response(error),
            };
            let work = async move {
                let _permit = permit;
                handle_git_receive_pack(&state, &org, &repo, access).await
            };
            let operation = tokio::spawn(work.in_current_span());
            match operation.await {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => git_error_response(error),
                Err(error) => git_error_response(ApiError::internal_message(format!(
                    "Git receive advertisement failed: {error}",
                ))),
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
            let folder = match authorized_git_read(&state, &headers, &org, &repo, &view).await {
                Ok(read) if read.source.context.record.vcs_backend == VcsBackend::Native => {
                    return native::upload_advertisement(&state, read, &view, protocol, permit)
                        .await;
                }
                Ok(read) => {
                    upload::fetch_folder::prepare(&state, read, &view, &GitFetchAsk::Advertisement)
                        .await
                        .map(|folder| folder.repo)
                }
                Err(error) => Err(error),
            };
            match folder {
                Ok(repo_path) => {
                    let timeout = state.runtime_budgets.git_command_timeout();
                    match blocking::run(move || {
                        let _permit = permit;
                        Ok(git_upload_pack_advertisement(&repo_path, protocol, timeout))
                    })
                    .await
                    {
                        Ok(response) => response,
                        Err(error) => git_advertisement_error(error.into_public_message()),
                    }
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
        Ok(Some(pusher)) => return native::receive(state, pusher, request).await,
        Ok(None) => {}
        Err(error) => return git_error_response(error),
    }
    let access = match receive_pack_access(&state, &headers, &org, &repo, &view).await {
        Ok(access) => access,
        Err(error) => return git_error_response(error),
    };
    let probe_deadline = state.runtime_budgets.git_command_timeout();
    let request = match answer_receive_pack_probe(request, probe_deadline).await {
        ReceivePackProbe::Answered(response) => return response,
        ReceivePackProbe::Upload(request) => request,
    };
    let permit = match state.runtime_budgets.admit_receive_pack().await {
        Ok(permit) => permit,
        Err(error) => return git_error_response(error),
    };

    let work = async move {
        let _permit = permit;
        receive_pack_request(state, headers, org, repo, request, access).await
    };
    tokio::spawn(work.in_current_span())
        .await
        .unwrap_or_else(|error| {
            git_error_response(ApiError::internal_message(format!(
                "Git receive operation failed: {error}"
            )))
        })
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

async fn receive_pack_request(
    state: AppState,
    headers: HeaderMap,
    org: String,
    repo: String,
    request: Request,
    access: ReceivePackAccess,
) -> Response {
    let base_publication =
        match crate::use_cases::request_base_publication::RequestBasePublicationHeaders::parse(
            &headers,
        ) {
            Ok(publication) => publication,
            Err(error) => return git_error_response(error),
        };
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let encoding = match git_request_encoding(&headers) {
        Ok(encoding) => encoding,
        Err(error) => return git_error_response(error),
    };
    if encoding == GitRequestEncoding::Gzip {
        return git_error_response(ApiError::bad_request(
            "gzip-encoded git receive-pack bodies are unsupported",
        ));
    }
    let content_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());

    match handle_git_receive_pack_body(
        &state,
        &org,
        &repo,
        ReceivePackBody {
            body: request.into_body(),
            content_length,
            content_type,
        },
        base_publication,
        access,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(
                owner = org,
                repo,
                status = %error.status(),
                diagnostic = error.operator_diagnostic(),
                "git receive-pack failed"
            );
            git_error_response(error)
        }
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
    if read.source.context.record.vcs_backend == VcsBackend::Native {
        return native::upload_pack(&state, read, &view, (body, protocol), permit).await;
    }
    let ask = match protocol.upload_pack_ask(&body) {
        Ok(ask) => ask,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let folder = match upload::fetch_folder::prepare(&state, read, &view, &ask).await {
        Ok(folder) => folder,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    if !folder.unprepared_refs.is_empty() {
        return match upload::git_ls_refs_response(
            folder,
            body,
            protocol,
            state.runtime_budgets.git_command_timeout(),
            permit,
        )
        .await
        {
            Ok(response) => response,
            Err(error) => git_upload_pack_error(error.into_public_message()),
        };
    }

    match git_upload_pack_response(
        folder.repo,
        &body,
        protocol,
        state.runtime_budgets.git_transfer_limits(),
        permit,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => git_upload_pack_error(error.into_public_message()),
    }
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

pub(crate) async fn receive_pack_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<ReceivePackAccess, ApiError> {
    let authorization = receive_pack_authorization(state, headers).await?;
    let push_intent = optional_push_intent_from_headers(headers)?;
    let access = git_receive::authorize(
        state,
        owner,
        repo_name,
        view,
        authorization,
        push_intent.as_deref(),
    )
    .await?;
    let native = state
        .metadata
        .repositories()
        .repository_access(owner, repo_name, None)
        .await?
        .is_some_and(|context| context.record.vcs_backend == VcsBackend::Native);
    if native {
        return Err(ApiError::conflict(format!(
            "{owner}/{repo_name} uses native Scope VCS; push it with scope push --native"
        )));
    }
    Ok(access)
}

fn optional_push_intent_from_headers(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get(PUSH_INTENT_HEADER) else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .map_err(|_| ApiError::forbidden("valid Scope push intent required"))?
        .trim();
    if value.is_empty() {
        Err(ApiError::forbidden("valid Scope push intent required"))
    } else {
        Ok(Some(value.to_string()))
    }
}

async fn handle_git_receive_pack(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    access: ReceivePackAccess,
) -> Result<Response, ApiError> {
    let preparation = git_receive::prepare(
        state,
        owner,
        repo_name,
        access,
        RequestRefSeeding::Advertise,
    )
    .await?;
    blocking::run(move || receive_pack_advertisement(preparation)).await
}

fn receive_pack_advertisement(preparation: ReceivePreparation) -> Result<Response, ApiError> {
    let remote_user = preparation.access.author_id().to_string();
    let staging_repo = TemporaryRepository(preparation.staging_repo);
    let mut cgi = git_receive_pack_advertisement(&staging_repo, &remote_user)?;
    if cgi.status.is_success() {
        cgi.body = advertise_additional_refs(&cgi.body, &preparation.advertised_request_refs)?;
    }
    Ok(cgi.into_response())
}

struct ReceivePackBody {
    body: Body,
    content_length: Option<u64>,
    content_type: Option<String>,
}

async fn handle_git_receive_pack_body(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    input: ReceivePackBody,
    base_publication: Option<
        crate::use_cases::request_base_publication::RequestBasePublicationHeaders,
    >,
    access: ReceivePackAccess,
) -> Result<Response, ApiError> {
    let commands =
        read_receive_pack_commands(input.body, state.runtime_budgets.git_command_timeout()).await?;
    let mut preparation = git_receive::prepare(
        state,
        owner,
        repo_name,
        access,
        RequestRefSeeding::Pushed(&commands.refs),
    )
    .await?;
    preparation.base_publication = base_publication;
    let remote_user = preparation.access.author_id().to_string();
    let staging_repo = TemporaryRepository(preparation.staging_repo.clone());
    let receive_started_at = Instant::now();
    let cgi = receive_pack::receive_pack(
        state,
        receive_pack::ReceivePackRun {
            staging_repo: &staging_repo,
            content_length: input.content_length,
            max_bytes: MAX_RECEIVE_PACK_BYTES,
            content_type: input.content_type,
            remote_user: &remote_user,
        },
        commands.body,
        preparation
            .deferred_request_objects
            .as_ref()
            .map(|requests| receive_pack::DeferredObjects {
                requests,
                refs_before: preparation.refs_before.as_deref(),
                leases: &mut preparation.request_object_leases,
            }),
    )
    .await?;
    let receive_elapsed = receive_started_at.elapsed();
    if cgi.status.is_success()
        && let Err(error) = git_receive::complete(
            state,
            owner,
            repo_name,
            &staging_repo,
            preparation,
            receive_elapsed,
        )
        .await
    {
        tracing::warn!(
            owner,
            repo = repo_name,
            status = %error.status(),
            diagnostic = error.operator_diagnostic(),
            "git receive-pack failed"
        );
        let prefix = if matches!(cgi.body.get(4), Some(1..=3)) {
            "\u{3}"
        } else {
            "ERR "
        };
        return Ok(git_response(
            "application/x-git-receive-pack-result",
            pkt_line(format!("{prefix}{}\n", error.into_public_message()).as_bytes()),
        ));
    }
    Ok(cgi.into_response())
}
