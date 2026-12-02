use super::segment_upload::{
    GitSegmentUploadHeartbeat, RemoteCleanup, begin_git_segment_upload,
    best_effort_delete_git_segment_identity, best_effort_delete_staged_git_segment,
};
use crate::{
    error::ApiError,
    git::{
        command::{
            git_ref_listing, git_stdout_text, prepare_git_subprocess, record_git_exit,
            truncated_git_stderr,
        },
        pool_pack::{PoolPackRevision, StagedPoolPack, stage_pool_pack},
    },
    state::AppState,
};
use scope_domain::repository::git::{GitHead, GitPoolPackStorage};
use scope_git::DEFAULT_GIT_BRANCH;
use scope_git::{PreparedGitPush, prepare_git_push};
use scope_git_process::{
    ProcessCancellation, ProcessLimits, StreamingProcessError, run_with_stdout,
};
use scope_storage::{GitSegmentReservation, GitStorageError, StagedGitSegment};
use std::{
    io::Read,
    path::Path as FsPath,
    process::Command,
    sync::{Arc, OnceLock},
    time::Instant,
};

pub(super) struct PushedCommit {
    pub(super) message: String,
    pub(super) committed_at_unix: i64,
}

pub(super) fn pushed_commit(
    staging_repo: &FsPath,
    head_oid: &str,
) -> Result<PushedCommit, ApiError> {
    let output = git_stdout_text(
        staging_repo,
        &["log", "-1", "--format=%ct%n%B", head_oid],
        "reading pushed commit",
    )?;
    let (committed_at, message) = output.split_once('\n').unwrap_or((output.as_str(), ""));
    let committed_at_unix = committed_at
        .trim()
        .parse()
        .map_err(|_| ApiError::internal_message("invalid pushed Git commit time"))?;
    let message = message.trim_end_matches(&['\r', '\n'][..]);
    let message = if message.trim().is_empty() {
        format!("Push to {DEFAULT_GIT_BRANCH}")
    } else {
        message.to_string()
    };
    Ok(PushedCommit {
        message,
        committed_at_unix,
    })
}

pub(crate) fn git_refs(staging_repo: &FsPath) -> Result<Vec<(String, String)>, ApiError> {
    let main_ref = format!("refs/heads/{DEFAULT_GIT_BRANCH}");
    git_ref_listing(
        staging_repo,
        &[&main_ref, "refs/tags"],
        "reading pushed refs",
    )
}

pub(super) fn describe_refs(refs: &[(String, String)]) -> String {
    if refs.is_empty() {
        return "none".to_string();
    }

    refs.iter()
        .map(|(name, oid)| format!("{name}@{}", oid.get(..12).unwrap_or(oid)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) struct StagedGitPush {
    pub(crate) head: GitHead,
    pub(crate) pack: StagedPoolPack,
}

pub(crate) struct StagedGitPack {
    pub(crate) staged_segment: StagedGitSegment,
    pub(crate) _upload_heartbeat: GitSegmentUploadHeartbeat,
}

pub(crate) enum PackedRevisions {
    Inline(Vec<u8>),
    Segment(Box<StagedGitPack>),
}

enum PackStreamError {
    Admission(ApiError),
    Storage(GitStorageError),
}

pub(crate) async fn pack_revisions(
    state: &AppState,
    repository_id: &str,
    repo: &FsPath,
    revisions: &[String],
    max_inline_bytes: u64,
) -> Result<PackedRevisions, ApiError> {
    let max_object_bytes = state
        .runtime_budgets
        .git_storage_limits()
        .max_object_bytes() as u64;
    let too_large = || {
        ApiError::payload_too_large(format!(
            "Git pack exceeds the {max_object_bytes} byte repository storage limit"
        ))
    };
    let revisions = revisions
        .iter()
        .map(|revision| format!("{revision}\n"))
        .collect::<String>();
    let mut command = Command::new("git");
    command
        .current_dir(repo)
        .args(["pack-objects", "--revs", "--stdout"]);
    let git_span = prepare_git_subprocess(&mut command)?;
    let upload = Arc::new(OnceLock::<GitSegmentReservation>::new());
    let consume = {
        let state = state.clone();
        let repository_id = repository_id.to_string();
        let upload = Arc::clone(&upload);
        let runtime = tokio::runtime::Handle::current();
        move |mut stdout: Box<dyn Read + Send>, cancellation: ProcessCancellation| {
            let mut prefix = Vec::new();
            (&mut stdout)
                .take(max_inline_bytes.min(max_object_bytes).saturating_add(1))
                .read_to_end(&mut prefix)
                .map_err(|error| PackStreamError::Storage(GitStorageError::Input(error)))?;
            if prefix.len() as u64 > max_object_bytes {
                return Err(PackStreamError::Storage(
                    GitStorageError::PlaintextLimitExceeded {
                        max_bytes: max_object_bytes,
                    },
                ));
            }
            if prefix.len() as u64 <= max_inline_bytes {
                return Ok(PackedRevisions::Inline(prefix));
            }
            let _ingest_permit = state
                .runtime_budgets
                .try_git_segment_ingest()
                .map_err(PackStreamError::Admission)?;
            let reservation = state
                .git_segment_store
                .reserve(&repository_id)
                .map_err(PackStreamError::Storage)?;
            upload.set(reservation.clone()).ok();
            let upload_heartbeat = runtime.block_on(async {
                tokio::select! {
                    started = begin_git_segment_upload(&state, &repository_id, &reservation) => {
                        started.map_err(PackStreamError::Admission)
                    }
                    () = cancellation.cancelled() => {
                        Err(PackStreamError::Storage(GitStorageError::Cancelled))
                    }
                }
            })?;
            let staged_segment = runtime
                .block_on(state.git_segment_store.ingest_reserved_blocking_reader(
                    &repository_id,
                    reservation,
                    std::io::Cursor::new(prefix).chain(stdout),
                    max_object_bytes,
                    Some(cancellation),
                ))
                .map_err(PackStreamError::Storage)?;
            Ok(PackedRevisions::Segment(Box::new(StagedGitPack {
                staged_segment,
                _upload_heartbeat: upload_heartbeat,
            })))
        }
    };
    let timeout = state.runtime_budgets.git_transfer_limits().pack_processing;
    let parent_span = tracing::Span::current();
    let output = tokio::task::spawn_blocking(move || {
        let _entered = parent_span.enter();
        let _entered = git_span.enter();
        let output = run_with_stdout(
            &mut command,
            Some(revisions.into_bytes()),
            ProcessLimits::new(timeout),
            "creating Git pool pack",
            consume,
        );
        if let Ok(output) = &output {
            record_git_exit(&git_span, output.status);
        }
        output
    })
    .await;
    let output = match output {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(StreamingProcessError::Process(error))) => Err((
            ApiError::infrastructure_unavailable(error.to_string()),
            if error.is_timeout() {
                RemoteCleanup::Deferred
            } else {
                RemoteCleanup::Attempt
            },
        )),
        Ok(Err(StreamingProcessError::Consumer(PackStreamError::Admission(error)))) => {
            Err((error, RemoteCleanup::Attempt))
        }
        Ok(Err(StreamingProcessError::Consumer(PackStreamError::Storage(
            GitStorageError::PlaintextLimitExceeded { .. },
        )))) => Err((too_large(), RemoteCleanup::Attempt)),
        Ok(Err(StreamingProcessError::Consumer(PackStreamError::Storage(error)))) => Err((
            ApiError::infrastructure_unavailable(error.to_string()),
            RemoteCleanup::Attempt,
        )),
        Err(error) => Err((ApiError::internal(error), RemoteCleanup::Attempt)),
    };
    let output = match output {
        Ok(output) => output,
        Err((error, remote_cleanup)) => {
            if let Some(reservation) = upload.get() {
                best_effort_delete_git_segment_identity(
                    state,
                    repository_id,
                    &reservation.segment_id,
                    &reservation.object_key,
                    remote_cleanup,
                )
                .await;
            }
            return Err(error);
        }
    };
    if !output.status.success() {
        if let PackedRevisions::Segment(staged) = &output.value {
            best_effort_delete_staged_git_segment(state, repository_id, &staged.staged_segment)
                .await;
        }
        return Err(ApiError::infrastructure_unavailable(format!(
            "creating Git pool pack: {}",
            truncated_git_stderr(&output.stderr).trim()
        )));
    }
    let staged = match output.value {
        PackedRevisions::Inline(pack) => return Ok(PackedRevisions::Inline(pack)),
        PackedRevisions::Segment(staged) => staged,
    };
    if let Err(error) = state
        .metadata
        .repositories()
        .mark_git_segment_upload_ready(
            &staged.staged_segment.segment,
            staged.staged_segment.encrypted_bytes,
            crate::persistence::unix_now()?,
        )
        .await
    {
        best_effort_delete_staged_git_segment(state, repository_id, &staged.staged_segment).await;
        return Err(error.into());
    }
    Ok(PackedRevisions::Segment(staged))
}

pub(crate) async fn git_push_from_repo(
    state: &AppState,
    repository_id: &str,
    repo: &FsPath,
    previous: Option<&GitHead>,
) -> Result<StagedGitPush, ApiError> {
    let path = repo.to_path_buf();
    let head_oid = crate::git::blocking::run(move || {
        let refname = format!("refs/heads/{DEFAULT_GIT_BRANCH}");
        let head = git_stdout_text(&path, &["rev-parse", &refname], "reading pushed Git head")?;
        Ok(head.trim().to_string())
    })
    .await?;
    let PreparedGitPush {
        head,
        owner,
        prerequisites,
    } = prepare_git_push(head_oid.clone(), previous)?;
    let pack_started = Instant::now();
    let pack = stage_pool_pack(
        state,
        repository_id,
        repo,
        PoolPackRevision {
            owner,
            head_oid,
            prerequisites,
        },
    )
    .await?;
    tracing::info!(
        incremental = previous.is_some(),
        pack_us = pack_started.elapsed().as_micros(),
        inline = matches!(pack.pack.storage, GitPoolPackStorage::Inline { .. }),
        pack_bytes = pack.pack.storage.stored_bytes(),
        success = true,
        "Git push pack timing"
    );
    Ok(StagedGitPush { head, pack })
}
