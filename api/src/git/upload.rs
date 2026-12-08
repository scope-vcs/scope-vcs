use crate::{
    config::{AWAITING_FIRST_PUSH_GIT_ERROR, GIT_UPLOAD_PACK},
    error::ApiError,
    git::{
        command::{
            git_command_output, git_command_output_with_timeout, prepare_git_subprocess,
            record_git_exit, truncated_git_stderr,
        },
        git_read_scope_user,
        transfer::GitTransferLimits,
    },
    runtime_budgets::RuntimePermit,
    state::AppState,
};
use axum::{
    body::{Body, Bytes},
    http::{
        HeaderMap, StatusCode,
        header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use scope_domain::{
    repository::RepoLifecycleState, repository::access::RepositoryActor, views::ViewId,
};
use scope_git_process::{ProcessCancellation, StreamingProcessError, run_with_stdout};
use scope_postgres::db::GitReadSource;
use std::{
    collections::BTreeSet, io::Read, path::Path as FsPath, process::Command, sync::OnceLock,
    time::Duration,
};
use tracing::Instrument as _;
pub(super) mod fetch_folder;
#[cfg(test)]
mod fetch_tests;
mod protocol;
mod reachability;
pub(crate) use protocol::GitProtocol;
use protocol::splice_ls_refs;

pub(crate) struct AuthorizedGitRead {
    pub(crate) source: GitReadSource,
    pub(crate) viewer_user_id: Option<String>,
}

#[cfg(test)]
pub(crate) async fn git_upload_pack_repo_for_request(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
    ask: &scope_domain::requests::GitFetchAsk,
) -> Result<crate::git::cache::GitRepoHandle, ApiError> {
    let read = authorized_git_read(state, headers, owner, repo_name, view).await?;
    Ok(fetch_folder::prepare(state, read, view, ask).await?.repo)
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
        (true, true, _)
            if context.record.vcs_backend == scope_domain::repository::VcsBackend::Native
                && !state.native_vcs_enabled =>
        {
            Err(crate::vcs::git_bridge::native_disabled(owner, repo_name))
        }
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

pub(crate) async fn git_upload_pack_response(
    repo: impl AsRef<FsPath> + Send + 'static,
    request: &[u8],
    protocol: GitProtocol,
    limits: GitTransferLimits,
    permit: RuntimePermit,
) -> Result<Response, ApiError> {
    upload_pack_response(repo, request, (protocol, false), limits, permit).await
}

pub(crate) async fn reachable_upload_pack_response(
    repo: impl AsRef<FsPath> + Send + 'static,
    request: &[u8],
    protocol: GitProtocol,
    limits: GitTransferLimits,
    permit: RuntimePermit,
) -> Result<Response, ApiError> {
    upload_pack_response(repo, request, (protocol, true), limits, permit).await
}

async fn upload_pack_response(
    repo: impl AsRef<FsPath> + Send + 'static,
    request: &[u8],
    (protocol, reachable_wants): (GitProtocol, bool),
    limits: GitTransferLimits,
    permit: RuntimePermit,
) -> Result<Response, ApiError> {
    let repo_path = repo.as_ref().to_path_buf();
    let mut request = request.to_vec();
    if repo_path.join("objects/info/alternates").is_file() {
        let validation_repo = repo_path.clone();
        let parent_span = tracing::Span::current();
        request = tokio::task::spawn_blocking(move || {
            let _entered = parent_span.enter();
            prepare_upload_pack_request(&validation_repo, &request)
        })
        .await
        .map_err(|error| {
            ApiError::internal_message(format!("Git upload-pack validation task failed: {error}"))
        })??;
    }
    let mut command = upload_pack_command(protocol, reachable_wants);
    command.arg("--stateless-rpc").arg(repo_path);
    let git_span = prepare_git_subprocess(&mut command)?;
    let (sender, receiver) = tokio::sync::mpsc::channel(2);
    let work = async move {
        let error_sender = sender.clone();
        let blocking_span = tracing::Span::current();
        let result = tokio::task::spawn_blocking(move || {
            let _entered = blocking_span.enter();
            let _permit = permit;
            let _repo = repo;
            let _entered = git_span.enter();
            let output = run_with_stdout(
                &mut command,
                Some(request),
                limits.streaming_process(),
                "Git upload-pack",
                move |mut stdout, cancellation| {
                    let mut buffer = vec![0_u8; 64 * 1024];
                    loop {
                        let read = stdout.read(&mut buffer)?;
                        if read == 0 {
                            return Ok::<_, std::io::Error>(());
                        }
                        send_upload_pack_chunk(
                            &sender,
                            Bytes::copy_from_slice(&buffer[..read]),
                            &cancellation,
                        )?;
                    }
                },
            );
            if let Ok(output) = &output {
                record_git_exit(&git_span, output.status);
            }
            output
        })
        .await;
        let stream_error = match result {
            Ok(Ok(output)) if output.status.success() => None,
            Ok(Ok(output)) => Some(format!(
                "Git upload-pack failed: {}",
                truncated_git_stderr(&output.stderr)
            )),
            Ok(Err(StreamingProcessError::Consumer(error)))
                if error.kind() == std::io::ErrorKind::BrokenPipe =>
            {
                None
            }
            Ok(Err(error)) => Some(error.to_string()),
            Err(error) => Some(format!("Git upload-pack task failed: {error}")),
        };
        if let Some(message) = stream_error
            && let Err(error) = error_sender.try_send(Err(std::io::Error::other(message)))
        {
            tracing::debug!(%error, "Git upload-pack stream closed before its error was delivered");
        }
    };
    tokio::spawn(work.in_current_span());

    Ok((
        StatusCode::OK,
        [
            (CONTENT_TYPE, "application/x-git-upload-pack-result"),
            (CACHE_CONTROL, "no-cache"),
        ],
        Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver)),
    )
        .into_response())
}

pub(crate) async fn git_ls_refs_response(
    folder: fetch_folder::FetchFolder,
    request: Vec<u8>,
    protocol: GitProtocol,
    timeout: Duration,
    permit: RuntimePermit,
) -> Result<Response, ApiError> {
    let listing = crate::git::blocking::run(move || {
        let _permit = permit;
        let mut command = git_upload_pack_command(protocol);
        command.arg("--stateless-rpc").arg(folder.repo.as_ref());
        let listing = git_command_output_with_timeout(&mut command, Some(request), timeout)?;
        splice_ls_refs(&listing, &folder.unprepared_refs)
    })
    .await?;
    Ok((
        StatusCode::OK,
        [
            (CONTENT_TYPE, "application/x-git-upload-pack-result"),
            (CACHE_CONTROL, "no-cache"),
        ],
        listing,
    )
        .into_response())
}

struct UploadPackPacket<'a> {
    start: usize,
    end: usize,
    payload: &'a [u8],
}

fn upload_pack_packets(request: &[u8]) -> Result<Vec<UploadPackPacket<'_>>, ApiError> {
    let mut packets = Vec::new();
    let mut offset = 0;
    while offset < request.len() {
        let start = offset;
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
        packets.push(UploadPackPacket {
            start,
            end: offset,
            payload,
        });
    }
    Ok(packets)
}

fn upload_pack_oid(object: &[u8]) -> Result<Vec<u8>, ApiError> {
    let oid = object
        .split(|byte| matches!(byte, b' ' | b'\n' | 0))
        .next()
        .unwrap_or_default();
    if oid.len() != 40 || !oid.iter().all(u8::is_ascii_hexdigit) {
        return Err(ApiError::bad_request("malformed Git upload-pack object ID"));
    }
    Ok(oid.to_ascii_lowercase())
}

fn prepare_upload_pack_request(repo_path: &FsPath, request: &[u8]) -> Result<Vec<u8>, ApiError> {
    let mut required = BTreeSet::new();
    let mut haves = BTreeSet::new();
    let mut have_packets = Vec::new();
    for packet in upload_pack_packets(request)? {
        let required_object = packet
            .payload
            .strip_prefix(b"want ")
            .or_else(|| packet.payload.strip_prefix(b"shallow "));
        if let Some(object) = required_object.or_else(|| packet.payload.strip_prefix(b"have ")) {
            let oid = upload_pack_oid(object)?;
            if required_object.is_some() {
                required.insert(oid);
            } else {
                haves.insert(oid.clone());
                have_packets.push((packet.start, packet.end, oid));
            }
        }
    }
    if required.is_empty() && haves.is_empty() {
        return Ok(request.to_vec());
    }
    let tips = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo_path)
            .args(["for-each-ref", "--format=%(objectname)"]),
        None,
    )?;
    for tip in tips.split(|byte| *byte == b'\n') {
        required.remove(tip);
        haves.remove(tip);
    }
    if required.is_empty() && haves.is_empty() {
        return Ok(request.to_vec());
    }
    let candidates = required.union(&haves).cloned().collect();
    let unreachable = reachability::unreachable_from_refs(repo_path, &candidates)?;
    let required = required
        .intersection(&unreachable)
        .cloned()
        .collect::<BTreeSet<_>>();
    let haves = haves
        .intersection(&unreachable)
        .cloned()
        .collect::<BTreeSet<_>>();
    if !required.is_empty() {
        return Err(ApiError::bad_request(
            "Git object is outside the visible refs; refs may have changed, retry fetch",
        ));
    }
    let mut unacknowledged = have_packets
        .iter()
        .all(|(_, _, oid)| haves.contains(oid))
        .then(|| pkt_line(format!("have {UNKNOWN_HAVE}\n").as_bytes()));
    let mut filtered = Vec::with_capacity(request.len());
    let mut copied_through = 0;
    for (packet_start, packet_end, oid) in have_packets {
        if haves.contains(&oid) {
            filtered.extend_from_slice(&request[copied_through..packet_start]);
            filtered.extend(unacknowledged.take().unwrap_or_default());
            copied_through = packet_end;
        }
    }
    filtered.extend_from_slice(&request[copied_through..]);
    Ok(filtered)
}

const UNKNOWN_HAVE: &str = "0000000000000000000000000000000000000000";

fn send_upload_pack_chunk(
    sender: &tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    chunk: Bytes,
    cancellation: &ProcessCancellation,
) -> std::io::Result<()> {
    let mut item = Ok(chunk);
    loop {
        if cancellation.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Git upload-pack client stopped reading before the transfer limits",
            ));
        }
        match sender.try_send(item) {
            Ok(()) => return Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "Git upload-pack client disconnected",
                ));
            }
            Err(tokio::sync::mpsc::error::TrySendError::Full(returned)) => item = returned,
        }
        std::thread::sleep(Duration::from_millis(1));
    }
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
    git_command_output_with_timeout(
        Command::new("git")
            .args(["init", "--bare", "--quiet", "--initial-branch=main"])
            .arg(folder.path()),
        None,
        timeout,
    )?;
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
    upload_pack_command(protocol, false)
}

fn upload_pack_command(protocol: GitProtocol, reachable_wants: bool) -> Command {
    let mut command = Command::new("git");
    protocol.configure(&mut command);
    command
        .args(["-c", "uploadpack.allowAnySHA1InWant=false", "-c"])
        .arg(format!(
            "uploadpack.allowReachableSHA1InWant={reachable_wants}"
        ))
        .args(["-c", "uploadpack.allowTipSHA1InWant=false", "upload-pack"]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_pack_chunk_send_stops_on_cancellation_when_live_receiver_is_full() {
        let (sender, _receiver) = tokio::sync::mpsc::channel(1);
        sender
            .try_send(Ok(Bytes::from_static(b"already full")))
            .unwrap();
        let cancellation = ProcessCancellation::new();
        let canceller = std::thread::spawn({
            let cancellation = cancellation.clone();
            move || {
                std::thread::sleep(Duration::from_millis(25));
                cancellation.cancel();
            }
        });

        let error = send_upload_pack_chunk(&sender, Bytes::from_static(b"blocked"), &cancellation)
            .unwrap_err();

        canceller.join().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn upload_pack_chunk_send_stops_when_receiver_is_closed() {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        drop(receiver);

        let error = send_upload_pack_chunk(
            &sender,
            Bytes::from_static(b"orphaned"),
            &ProcessCancellation::new(),
        )
        .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
}
