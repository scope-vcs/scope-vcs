use crate::{
    error::{ApiError, ErrorKind},
    runtime_budgets::RuntimeBudgets,
};
use scope_git_process::{
    ProcessCancellation, ProcessLimits, STDERR_DIAGNOSTIC_BYTES, run_cancellable, truncated_stderr,
};
use std::{
    fs::OpenOptions,
    io::Write as _,
    path::Path as FsPath,
    process::{Command, ExitStatus, Output},
    time::Duration,
};

pub(crate) const MAX_GIT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
pub(crate) const TOO_MUCH_MEMORY: &str = "Git needs more memory for this than Scope allows; the usual causes are very long commit messages and very large files";

pub(crate) fn git_process_output(
    command: &mut Command,
    stdin: Option<Vec<u8>>,
    limits: ProcessLimits,
) -> Result<Output, ApiError> {
    cancellable_git_process_output(command, stdin, limits, &ProcessCancellation::new())
}

pub(crate) fn cancellable_git_process_output(
    command: &mut Command,
    stdin: Option<Vec<u8>>,
    limits: ProcessLimits,
    cancellation: &ProcessCancellation,
) -> Result<Output, ApiError> {
    let span = prepare_git_subprocess(command)?;
    let _entered = span.enter();
    let limits = limits.or_max_memory_bytes(MAX_GIT_MEMORY_BYTES);
    let output = run_cancellable(command, stdin, limits, "Git command", cancellation)
        .inspect(|output| record_git_exit(&span, output.status))
        .map_err(|error| {
            if error.is_stdout_limit() {
                ApiError::payload_too_large(error.to_string())
            } else {
                ApiError::infrastructure_unavailable(error.to_string())
            }
        })?;
    if output.status.code().is_none() {
        return Err(ApiError::infrastructure_unavailable("Git was killed"));
    }
    if !output.status.success() && ran_out_of_memory(&output.stderr) {
        tracing::warn!("Git needed more memory than one step may use");
        return Err(ApiError::payload_too_large(TOO_MUCH_MEMORY));
    }
    Ok(output)
}

fn ran_out_of_memory(stderr: &[u8]) -> bool {
    const REPORTS: [&str; 8] = [
        "Out of memory, ",
        "inflate: out of memory",
        "inflateInit: out of memory",
        "inflateInit2: out of memory",
        "deflate: out of memory",
        "deflateInit: out of memory",
        "deflateInit2: out of memory",
        "mmap failed: Cannot allocate memory",
    ];
    String::from_utf8_lossy(stderr)
        .split('\n')
        .filter_map(|line| {
            line.strip_prefix("fatal: ")
                .or_else(|| line.strip_prefix("error: "))
        })
        .any(|message| REPORTS.iter().any(|report| message.starts_with(report)))
}

pub(crate) fn prepare_git_subprocess(command: &mut Command) -> Result<tracing::Span, ApiError> {
    let configured_count = match command
        .get_envs()
        .find(|(key, _)| *key == "GIT_CONFIG_COUNT")
    {
        Some((_, value)) => value.map(std::ffi::OsString::from),
        None => std::env::var_os("GIT_CONFIG_COUNT"),
    };
    let count = match configured_count {
        Some(value) if value.is_empty() => 0,
        Some(value) => value
            .to_str()
            .and_then(|value| {
                value
                    .trim_start_matches(|ch: char| ch.is_ascii_whitespace())
                    .parse::<i64>()
                    .ok()
            })
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| ApiError::infrastructure_unavailable("invalid Git config count"))?,
        None => 0,
    };
    let next_count = count.checked_add(2).ok_or_else(|| {
        ApiError::infrastructure_unavailable("Git config count exceeds supported range")
    })?;
    for (index, (key, value)) in [("maintenance.auto", "false"), ("gc.auto", "0")]
        .into_iter()
        .enumerate()
    {
        let index = count + index as u32;
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    command
        .env("GIT_CONFIG_COUNT", next_count.to_string())
        .env("GIT_TERMINAL_PROMPT", "0");
    let subcommand = git_subcommand(command);
    Ok(tracing::info_span!(
        "git subprocess",
        otel.name = %format!("git {subcommand}"),
        otel.kind = "internal",
        git.subcommand = subcommand,
        process.exit.code = tracing::field::Empty,
    ))
}

pub(crate) fn record_git_exit(span: &tracing::Span, status: ExitStatus) {
    if let Some(code) = status.code() {
        span.record("process.exit.code", code);
    }
}

fn git_subcommand(command: &Command) -> &'static str {
    const GIT_SUBCOMMANDS: [&str; 45] = [
        "add",
        "apply",
        "branch",
        "bundle",
        "cat-file",
        "check-ref-format",
        "checkout",
        "clone",
        "commit",
        "commit-tree",
        "config",
        "diff",
        "diff-tree",
        "fetch",
        "for-each-ref",
        "fsck",
        "hash-object",
        "http-backend",
        "index-pack",
        "init",
        "log",
        "ls-remote",
        "ls-tree",
        "merge",
        "merge-base",
        "merge-tree",
        "mktree",
        "multi-pack-index",
        "pack-objects",
        "push",
        "read-tree",
        "rebase",
        "receive-pack",
        "reset",
        "rev-list",
        "rev-parse",
        "show",
        "show-ref",
        "symbolic-ref",
        "tag",
        "update-index",
        "update-ref",
        "upload-pack",
        "verify-pack",
        "write-tree",
    ];
    let mut args = command.get_args();
    while let Some(arg) = args.next().and_then(|value| value.to_str()) {
        if matches!(
            arg,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--config-env"
        ) {
            args.next();
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        return GIT_SUBCOMMANDS
            .iter()
            .copied()
            .find(|name| *name == arg)
            .unwrap_or("other");
    }
    "other"
}

pub(crate) fn init_bare(repo: &FsPath, timeout: Duration) -> Result<(), ApiError> {
    let mut command = Command::new("git");
    command.args(["init", "--bare", "--quiet", "--initial-branch=main"]);
    git_command_output_with_timeout(command.arg(repo), None, timeout)?;
    let mut config = OpenOptions::new()
        .append(true)
        .open(repo.join("config"))
        .map_err(ApiError::internal)?;
    config
        .write_all(b"[core]\n\tfsync = none\n\tbigFileThreshold = 64m\n")
        .map_err(ApiError::internal)
}

pub(crate) fn git_command_output_with_timeout(
    command: &mut Command,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Vec<u8>, ApiError> {
    let output = cancellable_git_process_output(
        command,
        stdin,
        ProcessLimits::new(timeout),
        &ProcessCancellation::new(),
    )?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(ApiError::infrastructure_unavailable(
        truncated_git_stderr(&output.stderr).trim(),
    ))
}

pub(crate) fn truncated_git_stderr(stderr: &[u8]) -> String {
    truncated_stderr(stderr, STDERR_DIAGNOSTIC_BYTES)
}

fn git_repo_command(repo: Option<&FsPath>, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    if let Some(repo) = repo {
        command.arg("-C").arg(repo);
    }
    command.args(args);
    command
}

pub(crate) fn run_git_output(
    repo: Option<&FsPath>,
    args: &[&str],
    action: &str,
) -> Result<Output, ApiError> {
    git_process_output(
        &mut git_repo_command(repo, args),
        None,
        ProcessLimits::new(RuntimeBudgets::default_git_command_timeout()),
    )
    .map_err(|error| {
        if error.kind == ErrorKind::PayloadTooLarge {
            return error;
        }
        ApiError::infrastructure_unavailable(format!(
            "failed {action}: {}",
            error.operator_diagnostic()
        ))
    })
}

pub(crate) fn successful_git_output(output: Output, action: &str) -> Result<Output, ApiError> {
    if output.status.success() {
        return Ok(output);
    }
    Err(ApiError::infrastructure_unavailable(format!(
        "{action}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

#[cfg(test)]
pub(crate) fn run_git(repo: Option<&FsPath>, args: &[&str], action: &str) -> Result<(), ApiError> {
    successful_git_output(run_git_output(repo, args, action)?, action).map(drop)
}

pub(crate) fn git_stdout_text(
    repo: &FsPath,
    args: &[&str],
    action: &str,
) -> Result<String, ApiError> {
    let output = successful_git_output(run_git_output(Some(repo), args, action)?, action)?;
    String::from_utf8(output.stdout).map_err(ApiError::bad_request)
}

pub(crate) fn git_is_ancestor(
    repo: &FsPath,
    ancestor: &str,
    descendant: &str,
    action: &str,
) -> Result<bool, ApiError> {
    let output = run_git_output(
        Some(repo),
        &["merge-base", "--is-ancestor", ancestor, descendant],
        action,
    )?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(ApiError::infrastructure_unavailable(format!(
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use scope_domain::repository::git::EMPTY_GIT_OID;
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn managed_git_commands_disable_terminal_prompts() {
        let mut command = Command::new("git");
        command.arg("ls-remote").env("GIT_TERMINAL_PROMPT", "1");
        prepare_git_subprocess(&mut command).unwrap();
        assert_eq!(
            command
                .get_envs()
                .find(|(key, _)| *key == "GIT_TERMINAL_PROMPT")
                .and_then(|(_, value)| value),
            Some(std::ffi::OsStr::new("0"))
        );
    }

    #[test]
    fn only_messages_from_the_local_git_count_as_running_out_of_memory() {
        for local in [
            "fatal: Out of memory, malloc failed (tried to allocate 5 bytes)",
            "warning: slow\nerror: Out of memory, malloc failed (tried to allocate 5 bytes)",
            "fatal: inflate: out of memory\nfatal: fetch-pack: invalid index-pack output",
        ] {
            assert!(ran_out_of_memory(local.as_bytes()), "{local}");
        }
        for other in [
            "remote: error: docs/Out of memory.md is not allowed",
            "remote: fatal: Out of memory, malloc failed\nerror: failed to push some refs",
            "remote: counting\rfatal: Out of memory, malloc failed",
            "fatal: remote error: Out of memory, try again",
            "error: open(\"Out of memory, notes.md\"): Permission denied",
            "warning: suboptimal pack - out of memory",
        ] {
            assert!(!ran_out_of_memory(other.as_bytes()), "{other}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_git_command_gets_a_memory_limit_without_asking() {
        let mut command = Command::new("sh");
        command.args(["-c", "read -r _; ulimit -d"]);
        let input = Some(b"go\n".to_vec());
        let limit =
            git_command_output_with_timeout(&mut command, input, Duration::from_secs(30)).unwrap();
        let limit = String::from_utf8(limit).unwrap();
        assert_eq!(limit.trim(), (MAX_GIT_MEMORY_BYTES / 1024).to_string());
    }

    #[test]
    fn ancestry_distinguishes_not_an_ancestor_from_git_failures() {
        let repo = temp_repo("ancestry");
        let first = commit(&repo, "first");
        let second = commit(&repo, "second");

        assert!(git_is_ancestor(&repo, &first, &second, "checking ancestry").unwrap());
        assert!(!git_is_ancestor(&repo, &second, &first, "checking ancestry").unwrap());

        let error =
            git_is_ancestor(&repo, EMPTY_GIT_OID, &second, "checking ancestry").unwrap_err();
        assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            error
                .operator_diagnostic()
                .starts_with("checking ancestry:")
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn large_files_pass_through_a_repository_without_being_held_in_memory() {
        const FILE_BYTES: u64 = 65 * 1024 * 1024;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("large");
        fs::File::create(&file)
            .and_then(|file| file.set_len(FILE_BYTES))
            .unwrap();
        let with_little_memory = |repo: &FsPath, args: &[&str], input: Vec<u8>| {
            let mut command = git_repo_command(Some(repo), args);
            command.env("GIT_ALLOC_LIMIT", "32m");
            let timeout = Duration::from_secs(60);
            git_command_output_with_timeout(&mut command, Some(input), timeout).unwrap()
        };
        let sender = folder.path().join("sender");
        init_bare(&sender, Duration::from_secs(60)).unwrap();
        let write = ["hash-object", "-w", file.to_str().unwrap()];
        let oid = with_little_memory(&sender, &write, Vec::new());
        let pack = with_little_memory(&sender, &["pack-objects", "--stdout", "-q"], oid.clone());
        for (name, unpack) in [
            ("loose", &["unpack-objects", "-q"]),
            ("packed", &["index-pack", "--stdin"]),
        ] {
            let receiver = folder.path().join(name);
            init_bare(&receiver, Duration::from_secs(60)).unwrap();
            with_little_memory(&receiver, unpack, pack.clone());
            let read = with_little_memory(&receiver, &["cat-file", "--batch"], oid.clone());
            assert!(read.len() as u64 > FILE_BYTES, "{name}");
        }
    }

    fn temp_repo(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "scope-git-command-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        run_git(Some(&path), &["init", "-q", "-b", "main"], "init").unwrap();
        path
    }

    fn commit(repo: &FsPath, name: &str) -> String {
        fs::write(repo.join(name), name).unwrap();
        run_git(Some(repo), &["add", "."], "add").unwrap();
        run_git(
            Some(repo),
            &[
                "-c",
                "user.name=Scope Tests",
                "-c",
                "user.email=scope@example.com",
                "commit",
                "-qm",
                name,
            ],
            "commit",
        )
        .unwrap();
        git_stdout_text(repo, &["rev-parse", "HEAD"], "head")
            .unwrap()
            .trim()
            .to_string()
    }
}
