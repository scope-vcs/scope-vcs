use crate::{
    error::ApiError,
    git::{
        command::{
            prepare_git_subprocess, record_git_exit, run_git, run_git_output, run_pack_sized_git,
            truncated_git_stderr,
        },
        pool_install::install_main_head,
    },
    state::AppState,
};
use scope_domain::repository::{RepositoryIncarnation, git::GitHead};
use scope_git::DEFAULT_GIT_BRANCH;
use scope_git_process::{ProcessCancellation, ProcessLimits, run_cancellable};
use std::{
    fs,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(crate) async fn restore_main_head(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    head: &GitHead,
    repo_root: &Path,
) -> Result<(), ApiError> {
    let repository_id = incarnation.repository_id();
    let started_at = Instant::now();
    let result = restore_main_head_inner(state, incarnation, head, repo_root).await;
    tracing::info!(
        repository_id,
        operation = "restore_main_head",
        duration_ms = started_at.elapsed().as_millis(),
        requested_sequence = head.push_sequence,
        success = result.is_ok(),
        "Git restore operation completed"
    );
    result
}

async fn restore_main_head_inner(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    head: &GitHead,
    repo_root: &Path,
) -> Result<(), ApiError> {
    let repository_id = incarnation.repository_id();
    let repo_root_for_cleanup = repo_root.to_path_buf();
    let parent_span = tracing::Span::current();
    tokio::task::spawn_blocking(move || {
        let _entered = parent_span.enter();
        if repo_root_for_cleanup.exists() {
            fs::remove_dir_all(repo_root_for_cleanup).map_err(ApiError::internal)?;
        }
        Ok::<_, ApiError>(())
    })
    .await
    .map_err(|error| {
        ApiError::internal_message(format!("Git restore cleanup task failed: {error}"))
    })??;
    run_timed_git_restore_phase_async(
        repository_id,
        "init",
        None,
        vec![
            "init".to_string(),
            "--bare".to_string(),
            repo_root.to_string_lossy().into_owned(),
        ],
        "initializing Git snapshot repo",
    )
    .await?;
    install_main_head(state, incarnation, repo_root, head).await?;
    advance_head(
        repository_id,
        repo_root,
        &head.head_oid,
        "restoring Git main head",
    )
    .await?;
    let verified_repository = repository_id.to_string();
    let verified_root = repo_root.to_path_buf();
    let head_oid = head.head_oid.clone();
    crate::git::blocking::run(move || {
        timed_git_restore_phase(&verified_repository, "fsck", || {
            run_pack_sized_git(
                Some(&verified_root),
                &["fsck", "--connectivity-only", &head_oid],
                "verifying restored Git main head",
            )
        })
    })
    .await?;
    run_timed_git_restore_phase_async(
        repository_id,
        "symbolic_ref",
        Some(repo_root.to_path_buf()),
        vec![
            "symbolic-ref".to_string(),
            "HEAD".to_string(),
            format!("refs/heads/{DEFAULT_GIT_BRANCH}"),
        ],
        "setting restored Git snapshot head",
    )
    .await?;
    Ok(())
}

pub(crate) async fn advance_head(
    repository_id: &str,
    repo_root: &Path,
    head_oid: &str,
    context: &'static str,
) -> Result<(), ApiError> {
    run_timed_git_restore_phase_async(
        repository_id,
        "update_ref",
        Some(repo_root.to_path_buf()),
        vec![
            "update-ref".to_string(),
            format!("refs/heads/{DEFAULT_GIT_BRANCH}"),
            head_oid.to_string(),
        ],
        context,
    )
    .await
}

pub(crate) fn main_head(repo_root: &Path) -> Result<String, ApiError> {
    let output = run_git_output(
        Some(repo_root),
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{DEFAULT_GIT_BRANCH}^{{commit}}"),
        ],
        "reading repository Git cache main head",
    )?;
    if !output.status.success() {
        return Err(ApiError::infrastructure_unavailable(
            "repository Git cache main head is unreadable",
        ));
    }
    String::from_utf8(output.stdout)
        .map(|head| head.trim().to_string())
        .map_err(ApiError::internal)
}

pub(crate) fn verify_connected_since(
    repository_id: &str,
    repo_root: &Path,
    previous_head: &str,
    head_oid: &str,
) -> Result<(), ApiError> {
    timed_git_restore_phase(repository_id, "verify_catch_up", || {
        let output = run_git_output(
            Some(repo_root),
            &[
                "rev-list",
                "--objects",
                "--missing=print",
                head_oid,
                &format!("^{previous_head}"),
            ],
            "verifying caught-up repository Git objects",
        )?;
        let missing = output
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|line| line.starts_with(b"?"));
        if output.status.success() && !missing {
            Ok(())
        } else {
            Err(ApiError::infrastructure_unavailable(format!(
                "caught-up main head {head_oid} is missing objects since {previous_head}"
            )))
        }
    })
}

pub(crate) fn install_verified_git_pack(
    repo_root: &Path,
    pack: &Path,
    timeout: Duration,
    cancellation: &ProcessCancellation,
) -> Result<(), ApiError> {
    let index = pack.with_extension("idx");
    if !index.is_file() {
        let temporary_root = pack
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| ApiError::internal_message("verified Git pack has no cache directory"))?
            .join(".tmp");
        fs::create_dir_all(&temporary_root).map_err(ApiError::internal)?;
        let temporary = tempfile::Builder::new()
            .prefix("index-")
            .suffix(".idx")
            .tempfile_in(temporary_root)
            .map_err(ApiError::internal)?;
        let mut command = Command::new("git");
        command
            .args(["index-pack", "--index-version=2", "-o"])
            .arg(temporary.path())
            .arg(pack);
        let span = prepare_git_subprocess(&mut command)?;
        let _entered = span.enter();
        let output = run_cancellable(
            &mut command,
            None,
            ProcessLimits::new(timeout),
            "indexing verified Git pack",
            cancellation,
        )
        .map_err(|error| ApiError::infrastructure_unavailable(error.to_string()))?;
        record_git_exit(&span, output.status);
        if !output.status.success() {
            return Err(ApiError::infrastructure_unavailable(format!(
                "indexing verified Git pack: {}",
                truncated_git_stderr(&output.stderr).trim()
            )));
        }
        fs::File::open(temporary.path())
            .and_then(|file| file.sync_all())
            .map_err(ApiError::internal)?;
        temporary
            .persist(&index)
            .map_err(|error| ApiError::internal(error.error))?;
        let pack_directory = index.parent().ok_or_else(|| {
            ApiError::internal_message("verified Git pack index has no parent directory")
        })?;
        fs::File::open(pack_directory)
            .and_then(|directory| directory.sync_all())
            .map_err(ApiError::internal)?;
    }
    let mut file = fs::File::open(pack).map_err(ApiError::internal)?;
    file.seek(SeekFrom::End(-20)).map_err(ApiError::internal)?;
    let mut trailer = [0_u8; 20];
    file.read_exact(&mut trailer).map_err(ApiError::internal)?;
    let basename = format!("pack-{}", hex::encode(trailer));
    let objects = repo_root.join("objects/pack");
    fs::create_dir_all(&objects).map_err(ApiError::internal)?;
    link_pack_file(pack, &objects.join(format!("{basename}.pack")))?;
    link_pack_file(&index, &objects.join(format!("{basename}.idx")))
}

fn link_pack_file(source: &Path, destination: &Path) -> Result<(), ApiError> {
    match fs::hard_link(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            fs::copy(source, destination)
                .map(|_| ())
                .map_err(ApiError::internal)
        }
        Err(error) => Err(ApiError::internal(error)),
    }
}

pub(crate) async fn run_timed_git_restore_phase_async(
    repository_id: &str,
    operation: &'static str,
    repo_root: Option<PathBuf>,
    args: Vec<String>,
    context: &'static str,
) -> Result<(), ApiError> {
    let repository_id = repository_id.to_string();
    let parent_span = tracing::Span::current();
    tokio::task::spawn_blocking(move || {
        let _entered = parent_span.enter();
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        run_timed_git_restore_phase(
            &repository_id,
            operation,
            repo_root.as_deref(),
            &args,
            context,
        )
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("Git restore task failed: {error}")))?
}

pub(crate) fn run_timed_git_restore_phase(
    repository_id: &str,
    operation: &'static str,
    repo_root: Option<&Path>,
    args: &[&str],
    context: &'static str,
) -> Result<(), ApiError> {
    timed_git_restore_phase(repository_id, operation, || {
        run_git(repo_root, args, context)
    })
}

fn timed_git_restore_phase(
    repository_id: &str,
    operation: &'static str,
    phase: impl FnOnce() -> Result<(), ApiError>,
) -> Result<(), ApiError> {
    let started_at = Instant::now();
    let result = phase();
    tracing::info!(
        repository_id,
        operation,
        duration_ms = started_at.elapsed().as_millis(),
        success = result.is_ok(),
        "Git restore operation completed"
    );
    result
}
