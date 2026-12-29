use crate::{
    config::{AWAITING_FIRST_PUSH_GIT_ERROR, GIT_UPLOAD_PACK},
    downloads::Download,
    error::ApiError,
    git::{
        command::{
            git_command_output_with_timeout, init_bare, prepare_git_subprocess, record_git_exit,
            truncated_git_stderr,
        },
        git_read_scope_user,
    },
    runtime_budgets::RuntimePermit,
    state::AppState,
    vcs::git_bridge::HistoryReach,
};
use axum::{
    body::Body,
    http::{
        HeaderMap, StatusCode,
        header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use scope_domain::{
    repository::RepoLifecycleState, repository::access::RepositoryActor, views::ViewId,
};
use scope_git_process::run_with_stdout;
use scope_postgres::db::GitReadSource;
use std::{
    io::Read,
    path::Path as FsPath,
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};
pub(crate) mod direct;
mod protocol;
mod skipped_refs;
pub(crate) use protocol::GitProtocol;
pub(crate) use skipped_refs::skipped_refs_notice;

pub(crate) fn partial_history_notice(reach: HistoryReach) -> Option<&'static str> {
    match reach {
        HistoryReach::Recent => None,
        HistoryReach::RecentFirst => Some(
            "Scope: this history is partial. Run git fetch --unshallow to get the older commits. If Git leaves main out or reports missing objects, add --update-shallow to git fetch or git pull.",
        ),
        HistoryReach::Full => Some(
            "Scope: this history is partial. Scope cannot send the older commits of this repository. If Git leaves main out or reports missing objects, add --update-shallow to git fetch or git pull.",
        ),
    }
}

pub(crate) struct AuthorizedGitRead {
    pub(crate) source: GitReadSource,
    pub(crate) viewer_user_id: Option<String>,
}

pub(crate) async fn authorized_git_read(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<AuthorizedGitRead, ApiError> {
    let anonymous = !headers.contains_key(AUTHORIZATION);
    let credentials_required = || ApiError::unauthorized("Git credentials required");
    let viewer_user_id = if anonymous {
        None
    } else {
        Some(git_read_scope_user(state, headers).await?.id)
    };
    let Some(source) = state
        .metadata
        .repositories()
        .git_read_source(owner, repo_name, viewer_user_id.as_deref())
        .await?
    else {
        return Err(if anonymous {
            credentials_required()
        } else {
            repo_not_found(owner, repo_name)
        });
    };
    let context = &source.context;
    if context.record.lifecycle_state != RepoLifecycleState::Ready {
        return Err(if anonymous {
            credentials_required()
        } else if context.access.actor == RepositoryActor::Owner {
            ApiError::forbidden(AWAITING_FIRST_PUSH_GIT_ERROR)
        } else {
            repo_not_found(owner, repo_name)
        });
    }
    let repository_readable = context.can_read(source.public_files_visible);
    match (repository_readable, context.can_read_view(view), anonymous) {
        (true, true, _) => Ok(AuthorizedGitRead {
            source,
            viewer_user_id,
        }),
        (_, _, true) => Err(credentials_required()),
        (false, _, false) => Err(repo_not_found(owner, repo_name)),
        (true, false, false) => Err(ApiError::not_found(format!(
            "Git view {view} of {owner}/{repo_name} not found"
        ))),
    }
}

fn repo_not_found(owner: &str, repo_name: &str) -> ApiError {
    ApiError::not_found(format!("repo {owner}/{repo_name} not found"))
}

pub(crate) fn reachable_upload_pack_response(
    repo: impl AsRef<FsPath> + Send + 'static,
    (request, notice): (Vec<u8>, Option<&'static str>),
    protocol: GitProtocol,
    (permit, download, folder): (RuntimePermit, Download, &FsPath),
) -> Result<Response, ApiError> {
    let mut command = upload_pack_command(protocol, true);
    if let Some(notice) = notice {
        command.arg("-c").arg(format!(
            "uploadpack.packObjectsHook=echo '{notice}' >&2; exec"
        ));
    }
    command
        .args(["upload-pack", "--stateless-rpc"])
        .arg(repo.as_ref());
    let git_span = prepare_git_subprocess(&mut command)?;
    let process_limits = download.limits().streaming_process();
    let (writer, unsent) = download.open(folder);
    let request_span = tracing::Span::current();
    tokio::task::spawn_blocking(move || {
        let _entered = request_span.enter();
        let _git_entered = git_span.enter();
        let started = Instant::now();
        let output = run_with_stdout(
            &mut command,
            Some(request),
            process_limits,
            "Git upload-pack",
            move |mut stdout, _| {
                let mut buffer = vec![0_u8; 64 * 1024];
                loop {
                    let read = stdout.read(&mut buffer)?;
                    if read == 0 {
                        return Ok::<_, std::io::Error>(writer);
                    }
                    writer.write(&buffer[..read])?;
                }
            },
        );
        drop((repo, permit));
        match output {
            Ok(output) => {
                record_git_exit(&git_span, output.status);
                let packing_us = started.elapsed().as_micros() as u64;
                tracing::info!(packing_us, "Git packed a download");
                output.value.finish(if output.status.success() {
                    Ok(())
                } else {
                    Err(std::io::Error::other(format!(
                        "Git upload-pack failed: {}",
                        truncated_git_stderr(&output.stderr)
                    )))
                });
            }
            Err(error) => tracing::info!(%error, "a Git download stopped before it was packed"),
        }
    });

    Ok((
        StatusCode::OK,
        [
            (CONTENT_TYPE, "application/x-git-upload-pack-result"),
            (CACHE_CONTROL, "no-cache"),
        ],
        Body::from_stream(super::fetch_timing::observe_first_byte(unsent)),
    )
        .into_response())
}

struct UploadPackPacket<'a> {
    payload: &'a [u8],
}

fn upload_pack_packets(request: &[u8]) -> Result<Vec<UploadPackPacket<'_>>, ApiError> {
    let mut packets = Vec::new();
    let mut offset = 0;
    while offset < request.len() {
        let header = request
            .get(offset..offset + 4)
            .ok_or_else(|| ApiError::bad_request("malformed Git upload-pack packet"))?;
        let length = pkt_line_length(header)
            .ok_or_else(|| ApiError::bad_request("malformed Git upload-pack packet"))?;
        offset += 4;
        if length <= 2 {
            continue;
        }
        if length < 4 {
            return Err(ApiError::bad_request("malformed Git upload-pack packet"));
        }
        let payload = request
            .get(offset..offset + length - 4)
            .ok_or_else(|| ApiError::bad_request("malformed Git upload-pack packet"))?;
        offset += length - 4;
        packets.push(UploadPackPacket { payload });
    }
    Ok(packets)
}

fn upload_pack_oid(object: &[u8]) -> Result<String, ApiError> {
    let oid = object
        .split(|byte| matches!(byte, b' ' | b'\n' | 0))
        .next()
        .unwrap_or_default();
    if oid.len() != 40 || !oid.iter().all(u8::is_ascii_hexdigit) {
        return Err(ApiError::bad_request("malformed Git upload-pack object ID"));
    }
    Ok(String::from_utf8_lossy(oid).to_ascii_lowercase())
}

static V2_CAPABILITIES: OnceLock<Vec<u8>> = OnceLock::new();

pub(crate) fn cached_v2_capabilities() -> Option<Vec<u8>> {
    V2_CAPABILITIES.get().cloned()
}

pub(crate) fn v2_capabilities(timeout: Duration) -> Result<Vec<u8>, ApiError> {
    if let Some(capabilities) = cached_v2_capabilities() {
        return Ok(capabilities);
    }
    let folder = tempfile::Builder::new()
        .prefix("scope-upload-capabilities-")
        .tempdir()
        .map_err(ApiError::internal)?;
    init_bare(folder.path(), timeout)?;
    let capabilities = git_command_output_with_timeout(
        git_upload_pack_command(GitProtocol::V2)
            .args(["--stateless-rpc", "--advertise-refs"])
            .arg(folder.path()),
        None,
        timeout,
    )?;
    Ok(V2_CAPABILITIES.get_or_init(|| capabilities).clone())
}

pub(crate) fn git_upload_pack_advertisement(
    repo_path: &FsPath,
    protocol: GitProtocol,
    timeout: Duration,
) -> Response {
    match git_command_output_with_timeout(
        git_upload_pack_command(protocol)
            .args(["--stateless-rpc", "--advertise-refs"])
            .arg(repo_path),
        None,
        timeout,
    ) {
        Ok(advertisement) => {
            let mut body = Vec::new();
            if protocol == GitProtocol::V0 {
                body.extend(pkt_line(
                    format!("# service={GIT_UPLOAD_PACK}\n").as_bytes(),
                ));
                body.extend_from_slice(b"0000");
            }
            body.extend(advertisement);
            git_response("application/x-git-upload-pack-advertisement", body)
        }
        Err(error) => git_advertisement_error(error.into_public_message()),
    }
}

fn git_upload_pack_command(protocol: GitProtocol) -> Command {
    let mut command = upload_pack_command(protocol, false);
    command.arg("upload-pack");
    command
}

fn upload_pack_command(protocol: GitProtocol, reachable_wants: bool) -> Command {
    let mut command = Command::new("git");
    protocol.configure(&mut command);
    command
        .args(["-c", "uploadpack.allowAnySHA1InWant=false", "-c"])
        .arg(format!(
            "uploadpack.allowReachableSHA1InWant={reachable_wants}"
        ))
        .args(["-c", "uploadpack.allowTipSHA1InWant=false"]);
    command
}

pub(crate) fn git_response(content_type: &'static str, body: Vec<u8>) -> Response {
    (
        StatusCode::OK,
        [(CONTENT_TYPE, content_type), (CACHE_CONTROL, "no-cache")],
        Body::from(body),
    )
        .into_response()
}

pub(crate) fn git_advertisement_error(message: impl AsRef<str>) -> Response {
    git_response(
        "application/x-git-upload-pack-advertisement",
        git_error_body(message.as_ref()),
    )
}

pub(crate) fn git_upload_pack_error(message: impl AsRef<str>) -> Response {
    git_response(
        "application/x-git-upload-pack-result",
        git_error_body(message.as_ref()),
    )
}

pub(crate) fn git_error_body(message: &str) -> Vec<u8> {
    pkt_line(format!("ERR {message}\n").as_bytes())
}

pub(crate) fn pkt_line_length(header: &[u8]) -> Option<usize> {
    std::str::from_utf8(header)
        .ok()
        .and_then(|header| usize::from_str_radix(header, 16).ok())
}

pub(crate) fn pkt_line(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 4;
    let mut line = format!("{len:04x}").into_bytes();
    line.extend_from_slice(payload);
    line
}
