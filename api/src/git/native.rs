use super::{
    GitRequestEncoding, ReceivePackProbe, answer_receive_pack_probe, git_error_response,
    git_request_encoding,
    native_push::{self, RefUpdate},
    receive_pack::{self, ReceivePackRun},
};
use crate::{
    config::MAX_RECEIVE_PACK_BYTES,
    error::ApiError,
    git::{
        blocking,
        http_backend::git_receive_pack_advertisement,
        upload::{
            AuthorizedGitRead, GitProtocol, git_advertisement_error, git_response,
            git_upload_pack_advertisement, git_upload_pack_error, git_upload_pack_response,
        },
    },
    runtime_budgets::RuntimePermit,
    state::AppState,
    vcs::git_bridge::{
        self, ExportedRepo, MAIN_GIT_REF, NativeGitPusher, NativeGitReader, REQUEST_GIT_REF_PREFIX,
    },
};
use axum::{
    extract::Request,
    http::header::{CONTENT_LENGTH, CONTENT_TYPE},
    response::Response,
};
use scope_domain::views::ViewId;
use std::path::Path;
use tracing::Instrument as _;

const RECEIVE_RESULT: &str = "application/x-git-receive-pack-result";

struct HeldExport {
    exported: ExportedRepo,
    _permit: RuntimePermit,
}

impl AsRef<Path> for HeldExport {
    fn as_ref(&self) -> &Path {
        self.exported.as_ref()
    }
}

async fn export_read(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
) -> Result<HeldExport, ApiError> {
    let permit = state.runtime_budgets.admit_native_vcs_read().await?;
    let reader = NativeGitReader::new(read.source, read.viewer_user_id, view);
    let exported = git_bridge::export_for_read(state, &reader).await?;
    Ok(HeldExport {
        exported,
        _permit: permit,
    })
}

pub(super) async fn upload_advertisement(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
    protocol: GitProtocol,
    permit: RuntimePermit,
) -> Response {
    let held = match export_read(state, read, view).await {
        Ok(held) => held,
        Err(error) => return git_advertisement_error(error.into_public_message()),
    };
    let timeout = state.runtime_budgets.git_command_timeout();
    blocking::run(move || {
        let _permit = permit;
        Ok(git_upload_pack_advertisement(
            held.as_ref(),
            protocol,
            timeout,
        ))
    })
    .await
    .unwrap_or_else(|error| git_advertisement_error(error.into_public_message()))
}

pub(super) async fn upload_pack(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
    (body, protocol): (Vec<u8>, GitProtocol),
    permit: RuntimePermit,
) -> Response {
    let held = match export_read(state, read, view).await {
        Ok(held) => held,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let limits = state.runtime_budgets.git_transfer_limits();
    git_upload_pack_response(held, &body, protocol, limits, permit)
        .await
        .unwrap_or_else(|error| git_upload_pack_error(error.into_public_message()))
}

pub(super) async fn receive_advertisement(state: AppState, pusher: NativeGitPusher) -> Response {
    let work = async move {
        let receive = state.runtime_budgets.admit_receive_pack().await?;
        let read = state.runtime_budgets.admit_native_vcs_read().await?;
        let exported = git_bridge::export_for_push(&state, &pusher).await?;
        let remote_user = pusher.user_id().to_string();
        blocking::run(move || {
            let _permits = (receive, read);
            let cgi = git_receive_pack_advertisement(exported.as_ref(), &remote_user)?;
            Ok(cgi.into_response())
        })
        .await
    };
    match tokio::spawn(work.in_current_span()).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => git_error_response(error),
        Err(error) => git_error_response(ApiError::internal_message(format!(
            "Git receive advertisement failed: {error}"
        ))),
    }
}

pub(super) async fn receive(
    state: AppState,
    pusher: NativeGitPusher,
    request: Request,
) -> Response {
    let deadline = state.runtime_budgets.git_command_timeout();
    let request = match answer_receive_pack_probe(request, deadline).await {
        ReceivePackProbe::Answered(response) => return response,
        ReceivePackProbe::Upload(request) => request,
    };
    let work = async move { receive_push(&state, &pusher, request).await };
    match tokio::spawn(work.in_current_span()).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => git_error_response(error),
        Err(error) => git_error_response(ApiError::internal_message(format!(
            "Git receive operation failed: {error}"
        ))),
    }
}

async fn receive_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    request: Request,
) -> Result<Response, ApiError> {
    let _receive = state.runtime_budgets.admit_receive_pack().await?;
    let _write = state.runtime_budgets.admit_native_vcs_write().await?;
    let headers = request.headers().clone();
    if git_request_encoding(&headers)? == GitRequestEncoding::Gzip {
        return Err(ApiError::bad_request(
            "gzip-encoded git receive-pack bodies are unsupported",
        ));
    }
    let header = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    let content_length = header(CONTENT_LENGTH).and_then(|value| value.trim().parse::<u64>().ok());
    let timeout = state.runtime_budgets.git_command_timeout();
    let commands = native_push::read_push_commands(request.into_body(), timeout).await?;
    let exported = git_bridge::export_for_push(state, pusher).await?;
    let content_length = commands.content_length(content_length);
    let cgi = receive_pack::receive_pack(
        state,
        ReceivePackRun {
            staging_repo: exported.as_ref(),
            content_length,
            max_bytes: MAX_RECEIVE_PACK_BYTES,
            content_type: header(CONTENT_TYPE),
            remote_user: pusher.user_id(),
        },
        commands.body,
        None,
    )
    .await?;
    let Some(report) = native_push::parse_report(&cgi.body).filter(|_| cgi.status.is_success())
    else {
        return Ok(cgi.into_response());
    };
    let mut statuses = Vec::with_capacity(commands.updates.len());
    for update in &commands.updates {
        let landed = report.refs.get(&update.refname).cloned();
        let status = match landed {
            _ if report.unpack != "ok" => Err(format!("unpack failed: {}", report.unpack)),
            Some(Err(reason)) => Err(reason),
            None => Err("Git did not report this ref".to_string()),
            Some(Ok(())) if commands.updates.len() != 1 => {
                Err("native Scope VCS accepts one ref per push".to_string())
            }
            Some(Ok(())) => settle(state, pusher, &exported, update)
                .await
                .map_err(|error| error.into_public_message()),
        };
        statuses.push((update.refname.clone(), status));
    }
    Ok(git_response(
        RECEIVE_RESULT,
        native_push::report_body(commands.client, &report.unpack, &statuses),
    ))
}

async fn settle(
    state: &AppState,
    pusher: &NativeGitPusher,
    exported: &ExportedRepo,
    update: &RefUpdate,
) -> Result<(), ApiError> {
    let new = update
        .new
        .clone()
        .ok_or_else(|| ApiError::bad_request("native Scope VCS does not delete refs over Git"))?;
    let repo = exported.as_ref().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    if update.refname == MAIN_GIT_REF {
        let old = update.old.clone();
        let change = blocking::run(move || {
            if let Some(old) = &old
                && !native_push::is_ancestor(&repo, old, &new, timeout)?
            {
                return Err(ApiError::conflict(
                    "refs/heads/main only accepts fast-forward pushes; pull --rebase and push again",
                ));
            }
            native_push::read_change(&repo, old.as_deref(), &new, timeout)
        })
        .await?;
        return git_bridge::push_main(state, pusher, exported, change).await;
    }
    let branch = update
        .refname
        .strip_prefix(REQUEST_GIT_REF_PREFIX)
        .ok_or_else(|| {
            ApiError::bad_request(
                "native Scope VCS accepts pushes to refs/heads/main and refs/requests/<branch> only",
            )
        })?
        .to_string();
    let main = exported.main_oid().cloned().ok_or_else(|| {
        ApiError::conflict("fetch refs/heads/main before pushing a request branch")
    })?;
    let (base, change) = blocking::run(move || {
        let base = native_push::merge_base(&repo, &main, &new, timeout)?.ok_or_else(|| {
            ApiError::conflict("request branches must be based on refs/heads/main")
        })?;
        let change = native_push::read_change(&repo, Some(&base), &new, timeout)?;
        Ok((base, change))
    })
    .await?;
    let base_zone_seqs = exported.commit_seqs.get(&base).cloned().ok_or_else(|| {
        ApiError::conflict(
            "request branches must start from a fetched refs/heads/main commit; fetch and rebase",
        )
    })?;
    git_bridge::push_request(state, pusher, &branch, base_zone_seqs, change).await
}
