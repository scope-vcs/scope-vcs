use crate::{
    error::ApiError,
    git::{
        command::{
            git_command_output_with_timeout, init_bare, prepare_git_subprocess, record_git_exit,
        },
        native_push::{MAX_COMMAND_BYTES, ZERO_OID},
        upload::pkt_line,
    },
    runtime_budgets::RuntimeBudgets,
    state::AppState,
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::Response,
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path as FsPath,
    process::{Command, Stdio},
    sync::OnceLock,
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
};
use tracing::Instrument as _;

fn cgi_repo(staging_repo: &FsPath) -> Result<(&FsPath, &str), ApiError> {
    let staging_parent = staging_repo
        .parent()
        .ok_or_else(|| ApiError::internal_message("staging repo is missing a parent"))?;
    let repo_name = staging_repo
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| ApiError::internal_message("staging repo has invalid path"))?;
    Ok((staging_parent, repo_name))
}

pub(crate) fn git_receive_pack_advertisement(
    staging_repo: &FsPath,
    remote_user: &str,
) -> Result<CgiResponse, ApiError> {
    let (staging_parent, repo_name) = cgi_repo(staging_repo)?;
    let mut command = Command::new("git");
    command
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", staging_parent)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", "GET")
        .env("PATH_INFO", format!("/{repo_name}/info/refs"))
        .env("QUERY_STRING", "service=git-receive-pack")
        .env("REMOTE_USER", remote_user)
        .env("CONTENT_LENGTH", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = git_command_output_with_timeout(
        &mut command,
        Some(Vec::new()),
        RuntimeBudgets::default_git_command_timeout(),
    )?;
    CgiResponse::parse(output)
}

static RECEIVE_CAPABILITIES: OnceLock<String> = OnceLock::new();

fn receive_capabilities() -> Result<&'static str, ApiError> {
    if let Some(capabilities) = RECEIVE_CAPABILITIES.get() {
        return Ok(capabilities);
    }
    let folder = tempfile::Builder::new()
        .prefix("scope-receive-capabilities-")
        .tempdir()
        .map_err(ApiError::internal)?;
    let repo = folder.path().join("repo.git");
    init_bare(&repo, RuntimeBudgets::default_git_command_timeout())?;
    let advertised = git_receive_pack_advertisement(&repo, "scope")?;
    let capabilities = String::from_utf8_lossy(&advertised.body)
        .split_once('\0')
        .and_then(|(_, rest)| rest.split_once('\n'))
        .map(|(capabilities, _)| capabilities.to_string())
        .ok_or_else(|| ApiError::internal_message("Git listed no receive-pack capabilities"))?;
    Ok(RECEIVE_CAPABILITIES.get_or_init(|| capabilities))
}

pub(super) fn receive_pack_listing(
    refs: &BTreeMap<String, String>,
    shallow: Option<&str>,
) -> Result<Vec<u8>, ApiError> {
    let capabilities = receive_capabilities()?;
    let mut body = pkt_line(b"# service=git-receive-pack\n");
    body.extend_from_slice(b"0000");
    let unborn = (refs.is_empty()).then_some(("capabilities^{}", ZERO_OID));
    let listed = refs
        .iter()
        .map(|(git_ref, oid)| (git_ref.as_str(), oid.as_str()));
    for (index, (git_ref, oid)) in unborn.into_iter().chain(listed).enumerate() {
        let line = if index == 0 {
            format!("{oid} {git_ref}\0{capabilities}\n")
        } else {
            format!("{oid} {git_ref}\n")
        };
        body.extend(pkt_line(line.as_bytes()));
    }
    if let Some(oid) = shallow {
        body.extend(pkt_line(format!("shallow {oid}\n").as_bytes()));
    }
    body.extend_from_slice(b"0000");
    Ok(body)
}

const LARGEST_OBJECT_IN_MEMORY: &str = "513m";
const MAX_RECEIVE_REPORT_BYTES: usize = 2 * MAX_COMMAND_BYTES;
const MAX_UNPACK_MEMORY_KIB: u64 = 1280 * 1024;
const FIRST_TRY_MEMORY_KIB: u64 = if cfg!(test) {
    16 * 1024
} else {
    MAX_UNPACK_MEMORY_KIB
};

pub(super) enum ReceivedPack {
    Answered(CgiResponse),
    TooLarge,
    StagingLimit,
    OutOfMemory,
    Abandoned,
}

fn git_with_memory(max_kib: u64) -> Command {
    let mut command = Command::new("sh");
    let limited = format!(r#"ulimit -d {max_kib}; exec git "$@""#);
    command.args(["-c", &limited, "--"]);
    command
}

pub(super) struct ReceivePackRun<'a> {
    pub(super) staging_repo: &'a FsPath,
    pub(super) content_length: Option<u64>,
    pub(super) max_bytes: usize,
    pub(super) content_type: Option<String>,
    pub(super) remote_user: &'a str,
    pub(super) accepts_shallow: bool,
    pub(super) one_thread: bool,
}

pub(super) async fn receive_pack(
    state: &AppState,
    run: ReceivePackRun<'_>,
    body: Body,
) -> Result<ReceivedPack, ApiError> {
    let clock = state.runtime_budgets.git_transfer_limits().start();
    let ReceivePackRun {
        staging_repo,
        content_length,
        max_bytes,
        content_type,
        remote_user,
        accepts_shallow,
        one_thread,
    } = run;
    let receive_started = Instant::now();
    if content_length.is_some_and(|length| length > max_bytes as u64) {
        return Err(ApiError::payload_too_large(
            "git receive-pack body is too large",
        ));
    }
    let (staging_parent, repo_name) = cgi_repo(staging_repo)?;
    let max_memory_kib = match one_thread {
        true => MAX_UNPACK_MEMORY_KIB,
        false => FIRST_TRY_MEMORY_KIB,
    };
    let mut command = tokio::process::Command::from(git_with_memory(max_memory_kib));
    command.args(["-c", "receive.unpackLimit=1"]);
    scope_git_process::limit_file_size(command.as_std_mut(), 2 * max_bytes as u64);
    if accepts_shallow {
        command.args(["-c", "receive.shallowUpdate=true"]);
    }
    if one_thread || cfg!(test) {
        command.args(["-c", "pack.threads=1"]);
    }
    command
        .arg("http-backend")
        .env("GIT_ALLOC_LIMIT", LARGEST_OBJECT_IN_MEMORY)
        .env("GIT_PROJECT_ROOT", staging_parent)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", "POST")
        .env("PATH_INFO", format!("/{repo_name}/git-receive-pack"))
        .env("QUERY_STRING", "")
        .env("REMOTE_USER", remote_user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    scope_git_process::configure_process_group(command.as_std_mut());
    if let Some(content_length) = content_length {
        command.env("CONTENT_LENGTH", content_length.to_string());
    }
    if let Some(content_type) = content_type {
        command.env("CONTENT_TYPE", content_type);
    }

    let git_span = prepare_git_subprocess(command.as_std_mut())?;
    let mut child = command.spawn().map_err(ApiError::internal)?;
    let mut process_group = GitProcessGroupGuard::new(child.id());
    let Some(stdin) = child.stdin.take() else {
        terminate_and_reap_git_child(&mut child, &mut process_group).await;
        return Err(ApiError::internal_message(
            "opening git http-backend stdin failed",
        ));
    };
    let Some(stdout) = child.stdout.take() else {
        terminate_and_reap_git_child(&mut child, &mut process_group).await;
        return Err(ApiError::internal_message(
            "opening git http-backend stdout failed",
        ));
    };
    let Some(stderr) = child.stderr.take() else {
        terminate_and_reap_git_child(&mut child, &mut process_group).await;
        return Err(ApiError::internal_message(
            "opening git http-backend stderr failed",
        ));
    };
    let mut stdout_task =
        tokio::spawn(read_git_pipe(stdout, MAX_RECEIVE_REPORT_BYTES + 1).in_current_span());
    let mut stderr_task = tokio::spawn(
        read_git_pipe(stderr, scope_git_process::STDERR_DIAGNOSTIC_BYTES).in_current_span(),
    );
    let process_deadline = clock.deadline();
    let writer = async move {
        let mut stream = body.into_data_stream();
        let mut written = 0usize;
        let mut stdin = Some(stdin);
        while let Some(chunk) = clock.next_upload_chunk(&mut stream).await? {
            let chunk = chunk.map_err(ApiError::bad_request)?;
            written = written
                .checked_add(chunk.len())
                .ok_or_else(|| ApiError::payload_too_large("git receive-pack body is too large"))?;
            if written > max_bytes {
                return Err(ApiError::payload_too_large(
                    "git receive-pack body is too large",
                ));
            }
            if let Some(open) = &mut stdin
                && let Err(error) = open.write_all(&chunk).await
            {
                if error.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(ApiError::internal(error));
                }
                stdin = None;
            }
        }
        if let Some(mut open) = stdin {
            open.shutdown().await.map_err(ApiError::internal)?;
        }
        Ok::<usize, ApiError>(written)
    };
    let transfer = async {
        let request_bytes = tokio::time::timeout_at(process_deadline, writer)
            .await
            .map_err(|_| ApiError::infrastructure_unavailable("git request upload timed out"))??;
        let output = tokio::time::timeout_at(
            clock.pack_processing_deadline(),
            collect_git_http_backend_output(&mut child, &mut stdout_task, &mut stderr_task),
        )
        .await
        .map_err(|_| ApiError::infrastructure_unavailable("git http-backend timed out"))??;
        Ok::<_, ApiError>((request_bytes, output))
    };
    let transferred = transfer.await;
    let (request_bytes, output) = match transferred {
        Ok(transferred) => transferred,
        Err(error) => {
            stop_git_http_backend(
                &mut child,
                &mut process_group,
                &mut stdout_task,
                &mut stderr_task,
            )
            .await;
            return Err(error);
        }
    };
    process_group.disarm();
    record_git_exit(&git_span, output.status);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("died of signal 9") {
        return Err(ApiError::infrastructure_unavailable(
            "Git was killed while it unpacked a push",
        ));
    }
    if stderr.contains("File too large") {
        return Ok(ReceivedPack::StagingLimit);
    }
    if stderr.contains("over limit") {
        tracing::warn!(
            request_bytes,
            "refused a push that unpacks to a very large file"
        );
        return Ok(ReceivedPack::TooLarge);
    }
    if stderr.to_ascii_lowercase().contains("out of memory") {
        tracing::warn!(
            request_bytes,
            one_thread,
            "Git ran out of memory for a push"
        );
        return Ok(ReceivedPack::OutOfMemory);
    }
    if !output.status.success() {
        let failure = format!("git http-backend failed: {}", stderr.trim());
        if output.status.code().is_none() {
            return Err(ApiError::infrastructure_unavailable(failure));
        }
        tracing::warn!(failure, "Git gave up on a push without a report");
        return Ok(ReceivedPack::Abandoned);
    }
    tracing::info!(
        request_bytes,
        receive_ms = receive_started.elapsed().as_millis(),
        "streamed Git receive-pack body"
    );
    if output.stdout.len() > MAX_RECEIVE_REPORT_BYTES {
        return Err(ApiError::payload_too_large(
            "git receive-pack report is too large",
        ));
    }
    CgiResponse::parse(output.stdout).map(ReceivedPack::Answered)
}

async fn read_git_pipe(
    mut pipe: impl tokio::io::AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = VecDeque::new();
    let mut buffer = [0; 8192];
    loop {
        let read = pipe.read(&mut buffer).await?;
        if read == 0 {
            return Ok(bytes.into());
        }
        let chunk = &buffer[read.saturating_sub(limit)..read];
        bytes.drain(..(bytes.len() + chunk.len()).saturating_sub(limit));
        bytes.extend(chunk);
    }
}

async fn collect_git_http_backend_output(
    child: &mut tokio::process::Child,
    stdout_task: &mut JoinHandle<std::io::Result<Vec<u8>>>,
    stderr_task: &mut JoinHandle<std::io::Result<Vec<u8>>>,
) -> Result<std::process::Output, ApiError> {
    let stdout = join_git_pipe(stdout_task, "stdout").await?;
    let stderr = join_git_pipe(stderr_task, "stderr").await?;
    let status = child.wait().await.map_err(ApiError::internal)?;
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

async fn join_git_pipe(
    task: &mut JoinHandle<std::io::Result<Vec<u8>>>,
    pipe: &str,
) -> Result<Vec<u8>, ApiError> {
    task.await
        .map_err(|_| ApiError::internal_message(format!("git http-backend {pipe} task panicked")))?
        .map_err(ApiError::internal)
}

async fn stop_git_http_backend(
    child: &mut tokio::process::Child,
    process_group: &mut GitProcessGroupGuard,
    stdout_task: &mut JoinHandle<std::io::Result<Vec<u8>>>,
    stderr_task: &mut JoinHandle<std::io::Result<Vec<u8>>>,
) {
    terminate_and_reap_git_child(child, process_group).await;
    for task in [stdout_task, stderr_task] {
        if !task.is_finished() {
            task.abort();
            task.await.ok();
        }
    }
}

async fn terminate_and_reap_git_child(
    child: &mut tokio::process::Child,
    process_group: &mut GitProcessGroupGuard,
) {
    process_group.kill();
    child.kill().await.ok();
    if let Err(error) = child.wait().await {
        tracing::warn!(%error, "failed to reap git http-backend process");
    }
}

struct GitProcessGroupGuard {
    process_id: Option<u32>,
}

impl GitProcessGroupGuard {
    fn new(process_id: Option<u32>) -> Self {
        Self { process_id }
    }

    fn kill(&mut self) {
        if let Some(process_id) = self.process_id.take() {
            scope_git_process::kill_process_group(process_id);
        }
    }

    fn disarm(&mut self) {
        self.process_id = None;
    }
}

impl Drop for GitProcessGroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

pub(crate) struct CgiResponse {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Vec<u8>,
}

impl CgiResponse {
    pub(crate) fn parse(output: Vec<u8>) -> Result<Self, ApiError> {
        let header_end = find_header_end(&output).ok_or_else(|| {
            ApiError::infrastructure_unavailable("git http-backend returned no headers")
        })?;
        let (headers, body) = output.split_at(header_end.0);
        let headers = String::from_utf8_lossy(headers);
        let mut status = StatusCode::OK;
        let mut parsed_headers = HeaderMap::new();

        for line in headers
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.eq_ignore_ascii_case("Status") {
                let code = value
                    .split_whitespace()
                    .next()
                    .and_then(|code| code.parse::<u16>().ok())
                    .ok_or_else(|| {
                        ApiError::infrastructure_unavailable("invalid git CGI status")
                    })?;
                status = StatusCode::from_u16(code).map_err(ApiError::internal)?;
            } else {
                let name = HeaderName::try_from(name.trim())
                    .map_err(|_| ApiError::infrastructure_unavailable("invalid git CGI header"))?;
                let value = HeaderValue::try_from(value.trim())
                    .map_err(|_| ApiError::infrastructure_unavailable("invalid git CGI header"))?;
                parsed_headers.append(name, value);
            }
        }

        Ok(Self {
            status,
            headers: parsed_headers,
            body: body[header_end.1..].to_vec(),
        })
    }

    pub(crate) fn into_response(self) -> Response {
        let mut response = Response::new(Body::from(self.body));
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers;
        response
    }
}

pub(crate) fn find_header_end(bytes: &[u8]) -> Option<(usize, usize)> {
    bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| (index, 4))
        .or_else(|| {
            bytes
                .windows(2)
                .position(|window| window == b"\n\n")
                .map(|index| (index, 2))
        })
}

#[cfg(test)]
mod listing_tests;

#[cfg(all(test, target_os = "linux"))]
mod process_tests {
    use super::*;
    use std::fs;
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[tokio::test]
    async fn git_output_is_drained_and_keeps_the_final_error() {
        let output = format!("{}File too large", "w".repeat(8190));
        let mut pipe = output.as_bytes();
        let error = b"File too large";
        assert_eq!(read_git_pipe(&mut pipe, error.len()).await.unwrap(), error);
        assert!(pipe.is_empty());
    }

    #[test]
    fn a_memory_limit_reaches_the_programs_git_starts() {
        let hash_in_a_child = |max_kib: u64| {
            let hashed = "alias.child=!head -c 32000000 /dev/zero | git hash-object --stdin";
            let mut command = git_with_memory(max_kib);
            command.args(["-c", hashed, "child"]).output().unwrap()
        };
        assert!(hash_in_a_child(128 * 1024).status.success());
        let stopped = hash_in_a_child(16 * 1024);
        assert!(String::from_utf8_lossy(&stopped.stderr).contains("ut of memory"));
    }

    #[tokio::test]
    async fn terminating_git_child_reaps_child_and_kills_its_process_group() {
        let mut command = tokio::process::Command::new("sh");
        command
            .arg("-c")
            .arg("sleep 30 & printf '%s\\n' $!; wait")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        scope_git_process::configure_process_group(command.as_std_mut());

        let mut child = command.spawn().expect("spawn test process group");
        let stdout = child.stdout.take().expect("test child stdout");
        let mut stdout = BufReader::new(stdout);
        let mut descendant = String::new();
        stdout
            .read_line(&mut descendant)
            .await
            .expect("read descendant pid");
        let descendant = descendant.trim().parse::<u32>().expect("descendant pid");

        let mut process_group = GitProcessGroupGuard::new(child.id());
        terminate_and_reap_git_child(&mut child, &mut process_group).await;

        assert!(child.id().is_none(), "direct child was not reaped");
        let mut descendant_state = None;
        for _ in 0..100 {
            descendant_state = fs::read_to_string(format!("/proc/{descendant}/stat"))
                .ok()
                .and_then(|stat| {
                    let command_end = stat.rfind(')')?;
                    stat[command_end + 2..]
                        .split_whitespace()
                        .next()
                        .map(str::to_string)
                });
            if descendant_state.as_deref().is_none_or(|state| state == "Z") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            descendant_state.as_deref().is_none_or(|state| state == "Z"),
            "descendant survived process-group kill in state {descendant_state:?}"
        );
    }
}
