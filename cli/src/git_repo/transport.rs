use super::*;
use crate::api::Bearer;
use crate::progress::{CancellationToken, run_cancellable};
use std::{io::Write as _, time::Duration};

mod retry;
use retry::with_git_retries;

const GIT_OPERATION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_GIT_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const GIT_STALE_LEASE_STATUS: &str = "(stale info)";
const GIT_REF_EXISTS_STATUS: &str = "(reference already exists)";
const GIT_SHALLOW_REFUSED_STATUS: &str = "shallow update not allowed";

#[derive(Debug)]
pub(crate) struct StaleRefLease;

impl std::fmt::Display for StaleRefLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the remote ref no longer holds the expected commit")
    }
}

impl std::error::Error for StaleRefLease {}

pub(crate) fn push_head_to_ref_with_bearer(
    destination: &str,
    commit_oid: &str,
    refname: &str,
    expected_oid: &str,
    bearer: Bearer<'_>,
    extra_headers: &[String],
) -> anyhow::Result<()> {
    let mut names_recorded_commit = refname.starts_with("refs/requests/")
        && !expected_oid.is_empty()
        && git_line(Path::new("."), &["rev-parse", "--is-shallow-repository"])? == "false";
    with_git_retries(|| {
        loop {
            let mut plan = git_push_ref_auth_plan(
                destination,
                commit_oid,
                refname,
                expected_oid,
                &bearer.current()?,
                extra_headers,
                inherited_git_config_count(),
            );
            if names_recorded_commit {
                plan.env
                    .push(COMPARE_WITH_EVERY_NAMED_COMMIT.map(String::from).into());
            }
            match run_push(plan, None) {
                Err(error) if names_recorded_commit && server_lacks_objects(&error) => {
                    names_recorded_commit = false;
                }
                pushed => return pushed,
            }
        }
    })
}

const COMPARE_WITH_EVERY_NAMED_COMMIT: [&str; 2] = ["GIT_SHALLOW_FILE", "/dev/null"];

fn server_lacks_objects(error: &anyhow::Error) -> bool {
    let reply = error.to_string();
    reply.contains("(unpack failed") || reply.contains("(missing necessary objects")
}

fn run_push(plan: GitCommandPlan, cwd: Option<&Path>) -> anyhow::Result<()> {
    let output = git_command(plan, cwd)
        .output()
        .context("run authenticated Scope request branch push")?;
    if !output.status.success()
        && String::from_utf8_lossy(&output.stderr).contains(GIT_STALE_LEASE_STATUS)
    {
        return Err(StaleRefLease.into());
    }
    finish_git_plan_output(output, "git push to Scope request ref failed")
}

pub(crate) fn push_first_commit_with_bearer(
    repo: &GitRepo,
    destination: &str,
    commit_oid: &str,
    refname: &str,
    bearer: Bearer<'_>,
) -> anyhow::Result<()> {
    let pushed = if git_line(repo, &["rev-parse", &format!("{commit_oid}^@")])?.is_empty() {
        push_head_to_ref_with_bearer(destination, commit_oid, refname, "", bearer, &[])
    } else {
        push_without_older_commits(repo, destination, (commit_oid, refname), bearer)
    };
    pushed.map_err(|error| {
        if error.to_string().contains(GIT_REF_EXISTS_STATUS) {
            StaleRefLease.into()
        } else {
            error
        }
    })
}

fn push_without_older_commits(
    repo: &GitRepo,
    destination: &str,
    (commit_oid, refname): (&str, &str),
    bearer: Bearer<'_>,
) -> anyhow::Result<()> {
    let push = |option: &str, history_start: Option<&Path>| {
        with_git_retries(|| {
            let mut plan = git_push_ref_auth_plan(
                destination,
                commit_oid,
                refname,
                "",
                &bearer.current()?,
                &[],
                inherited_git_config_count(),
            );
            plan.args.push(option.to_string());
            if let Some(file) = history_start {
                plan.env.push((
                    "GIT_SHALLOW_FILE".to_string(),
                    file.to_string_lossy().into_owned(),
                ));
            }
            run_push(plan, Some(repo))
        })
    };
    push("--dry-run", None)?;
    let mut history_start = tempfile::NamedTempFile::new()?;
    writeln!(history_start, "{commit_oid}")?;
    match push("--no-verify", Some(history_start.path())) {
        Err(error) if error.to_string().contains(GIT_SHALLOW_REFUSED_STATUS) => {
            push("--no-verify", None)
        }
        pushed => pushed,
    }
}

pub(crate) fn clone_with_bearer(
    remote_url: &str,
    bearer: Bearer<'_>,
    destination: Option<&Path>,
) -> anyhow::Result<()> {
    let plan = git_clone_auth_plan(
        remote_url,
        &bearer.current()?,
        destination,
        inherited_git_config_count(),
    );
    run_git_plan_output(
        plan,
        None,
        "run authenticated Scope git clone",
        "git clone from Scope failed",
    )
}

const GIT_REF_NOT_JOINED: &str = "because shallow roots are not allowed to be updated";
const FETCH_FAILED: &str = "git fetch from Scope failed";
const ALLOW_OLDER_START: &str = "--update-shallow";
const REQUEST_REFSPEC_PREFIX: &str = "+refs/requests/";

pub(crate) fn fetch_scope_remote_refs_with_bearer(
    repo: &GitRepo,
    destination: &str,
    remote: &str,
    bearer: Bearer<'_>,
) -> anyhow::Result<()> {
    with_git_retries(|| {
        let plan = git_fetch_refs_auth_plan(
            destination,
            remote,
            &bearer.current()?,
            inherited_git_config_count(),
        );
        let output = git_command(plan, Some(&repo.root))
            .output()
            .context("fetch Scope refs")?;
        finish_main_fetch(output, remote, FETCH_FAILED)
    })?;
    let main = crate::push::DEFAULT_SCOPE_BRANCH;
    let refused_silently = !last_fetch_lists(repo, main)?;
    if !refused_silently || scope_remote_head_oid(repo, remote, main)?.is_none() {
        return Ok(());
    }
    fetch_scope_remote_with_bearer(repo, destination, remote, main, bearer, None, FETCH_FAILED)
}

fn last_fetch_lists(repo: &GitRepo, branch: &str) -> anyhow::Result<bool> {
    let path = git_line(repo, &["rev-parse", "--git-path", "FETCH_HEAD"])?;
    let listed = std::fs::read(repo.join(path)).unwrap_or_default();
    Ok(String::from_utf8_lossy(&listed).contains(&format!("\tbranch '{branch}' of ")))
}

fn fetch_refspecs_output(
    repo: &GitRepo,
    destination: &str,
    refspecs: &[String],
    bearer: Bearer<'_>,
) -> anyhow::Result<Output> {
    let plan = git_fetch_refspecs_plan(
        destination,
        refspecs,
        &bearer.current()?,
        inherited_git_config_count(),
    );
    git_command(plan, Some(&repo.root))
        .output()
        .context("fetch Scope refs")
}

pub(crate) fn fetch_scope_refspecs_with_bearer(
    repo: &GitRepo,
    destination: &str,
    refspecs: &[String],
    bearer: Bearer<'_>,
) -> anyhow::Result<()> {
    with_git_retries(|| {
        let output = fetch_refspecs_output(repo, destination, refspecs, bearer)?;
        finish_git_plan_output(output, FETCH_FAILED)
    })
}

pub(crate) fn fetch_existing_refspecs_with_bearer(
    repo: &GitRepo,
    destination: &str,
    refspecs: &[String],
    bearer: Bearer<'_>,
    failure: &str,
) -> anyhow::Result<bool> {
    with_git_retries(|| {
        let output = fetch_refspecs_output(repo, destination, refspecs, bearer)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let missing = !output.status.success() && stderr.contains("couldn't find remote ref");
        if missing || (refspecs.len() > 1 && stderr.contains(GIT_REF_NOT_JOINED)) {
            return Ok(false);
        }
        finish_git_plan_output(output, failure).map(|()| true)
    })
}

pub(crate) fn fetch_scope_ref_with_bearer(
    repo: &GitRepo,
    destination: &str,
    (source, tracking): (&str, &str),
    bearer: Bearer<'_>,
) -> anyhow::Result<Option<String>> {
    let refspecs = [format!("+{source}:{tracking}")];
    if !fetch_existing_refspecs_with_bearer(repo, destination, &refspecs, bearer, FETCH_FAILED)? {
        git_output_in_repo(repo, &["update-ref", "-d", tracking])?;
        return Ok(None);
    }
    let output = git_output_in_repo(repo, &["rev-parse", "--verify", tracking])?;
    if !output.status.success() {
        anyhow::bail!("the fetch did not produce {tracking}");
    }
    Ok(Some(String::from_utf8(output.stdout)?.trim().to_string()))
}

pub(crate) fn fetch_scope_remote_with_bearer(
    repo: &GitRepo,
    destination: &str,
    remote: &str,
    branch: &str,
    bearer: Bearer<'_>,
    cancellation: Option<&CancellationToken>,
    failure: &str,
) -> anyhow::Result<()> {
    with_git_retries(|| {
        let plan = git_fetch_auth_plan(
            destination,
            remote,
            branch,
            &bearer.current()?,
            inherited_git_config_count(),
        );
        let mut command = git_command(plan, Some(&repo.root));
        let output = match cancellation {
            Some(cancellation) => run_cancellable(
                &mut command,
                None,
                cancellation,
                GIT_OPERATION_TIMEOUT,
                MAX_GIT_STDOUT_BYTES,
            ),
            None => command.output().map_err(Into::into),
        }
        .context("refresh Scope Git remote before push review")?;
        finish_main_fetch(output, remote, failure)
    })
}

pub(crate) fn git_push_ref_auth_plan(
    destination: &str,
    commit_oid: &str,
    refname: &str,
    expected_oid: &str,
    bearer_token: &str,
    extra_headers: &[String],
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    let mut headers = vec![format!("Authorization: Bearer {bearer_token}")];
    headers.extend_from_slice(extra_headers);
    git_auth_plan(
        vec![
            "-c".to_string(),
            "push.recurseSubmodules=no".to_string(),
            "push".to_string(),
            format!("--force-with-lease={refname}:{expected_oid}"),
            destination.to_string(),
            format!("{commit_oid}:{refname}"),
        ],
        destination,
        &headers,
        inherited_config_count,
    )
}

pub(crate) fn git_clone_auth_plan(
    remote_url: &str,
    bearer_token: &str,
    destination: Option<&Path>,
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    let mut args = vec!["clone".to_string(), remote_url.to_string()];
    if let Some(destination) = destination {
        args.push(destination.to_string_lossy().to_string());
    }
    git_auth_plan(
        args,
        remote_url,
        &[format!("Authorization: Bearer {bearer_token}")],
        inherited_config_count,
    )
}

pub(crate) fn scope_branch_refspec(remote: &str, branch: &str) -> String {
    format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}")
}

pub(crate) fn git_fetch_auth_plan(
    destination: &str,
    remote: &str,
    branch: &str,
    bearer_token: &str,
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    git_fetch_refspecs_plan(
        destination,
        &[scope_branch_refspec(remote, branch)],
        bearer_token,
        inherited_config_count,
    )
}

fn git_fetch_refspecs_plan(
    destination: &str,
    refspecs: &[String],
    bearer_token: &str,
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    let mut args = [
        "-c",
        "protocol.version=2",
        "fetch",
        "--no-tags",
        destination,
    ]
    .map(String::from)
    .to_vec();
    let leaves_main_alone = refspecs
        .iter()
        .all(|refspec| refspec.starts_with(REQUEST_REFSPEC_PREFIX));
    if leaves_main_alone {
        args.push(ALLOW_OLDER_START.to_string());
    }
    args.extend_from_slice(refspecs);
    git_auth_plan(
        args,
        destination,
        &[format!("Authorization: Bearer {bearer_token}")],
        inherited_config_count,
    )
}

pub(crate) fn git_fetch_refs_auth_plan(
    destination: &str,
    remote: &str,
    bearer_token: &str,
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    git_auth_plan(
        vec![
            "-c".to_string(),
            "protocol.version=2".to_string(),
            "fetch".to_string(),
            "--prune".to_string(),
            remote.to_string(),
        ],
        destination,
        &[format!("Authorization: Bearer {bearer_token}")],
        inherited_config_count,
    )
}

pub(super) fn git_listing_command(repo: &Path, url: &str, bearer_token: &str) -> Command {
    let plan = git_auth_plan(
        [
            "-c",
            "protocol.version=2",
            "-c",
            "credential.helper=",
            "ls-remote",
            url,
        ]
        .map(String::from)
        .to_vec(),
        url,
        &[format!("Authorization: Bearer {bearer_token}")],
        inherited_git_config_count(),
    );
    let mut command = git_command(plan, Some(repo));
    command
        .env("GIT_ASKPASS", "")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn git_auth_plan(
    args: Vec<String>,
    destination: &str,
    headers: &[String],
    inherited_config_count: Option<usize>,
) -> GitCommandPlan {
    let first_index = inherited_config_count.unwrap_or(0);
    let [redirects, sign_in] = sign_in_first_keys(destination);
    let settings = headers
        .iter()
        .map(|header| (format!("http.{destination}.extraHeader"), header.as_str()))
        .chain([(redirects, "false"), (sign_in, "none")])
        .collect::<Vec<_>>();
    let mut env = vec![(
        "GIT_CONFIG_COUNT".to_string(),
        (first_index + settings.len()).to_string(),
    )];
    for (offset, (key, value)) in settings.into_iter().enumerate() {
        let index = first_index + offset;
        env.push((format!("GIT_CONFIG_KEY_{index}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value.to_string()));
    }
    GitCommandPlan { args, env }
}

fn inherited_git_config_count() -> Option<usize> {
    env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|value| value.parse().ok())
}

fn git_command(plan: GitCommandPlan, cwd: Option<&Path>) -> Command {
    let mut command = Command::new("git");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.env("LC_ALL", "C");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.args(plan.args);
    command.envs(plan.env);
    command
}

fn run_git_plan_output(
    plan: GitCommandPlan,
    cwd: Option<&Path>,
    context: &str,
    failure: &str,
) -> anyhow::Result<()> {
    let output = git_command(plan, cwd)
        .output()
        .with_context(|| context.to_string())?;
    finish_git_plan_output(output, failure)
}

fn finish_main_fetch(output: Output, remote: &str, failure: &str) -> anyhow::Result<()> {
    if String::from_utf8_lossy(&output.stderr).contains(GIT_REF_NOT_JOINED) {
        return Err(crate::error::CliError::conflict(format!(
            "Scope main was not updated: this clone is too far behind for Git to join its history to Scope's. Run git fetch --depth=2147483647 {remote}, then try again. If Git then reports unrelated histories, clone the repository again and move unpushed commits there with git format-patch and git am."
        ))
        .into());
    }
    finish_git_plan_output(output, failure)
}

fn finish_git_plan_output(output: Output, failure: &str) -> anyhow::Result<()> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(crate::error::CliError::git_failure(failure, stderr).into());
    }
    Ok(())
}
