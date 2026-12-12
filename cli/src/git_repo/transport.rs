use super::*;
use crate::api::Bearer;
use crate::progress::{CancellationToken, run_cancellable};
use std::time::Duration;

mod retry;
use retry::with_git_retries;

const GIT_OPERATION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_GIT_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const GIT_STALE_LEASE_STATUS: &str = "(stale info)";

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
    with_git_retries(|| {
        let output = GitAuth::new(destination, bearer)
            .push(commit_oid, refname, expected_oid, extra_headers)?
            .output()
            .context("run authenticated Scope request branch push")?;
        if !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains(GIT_STALE_LEASE_STATUS)
        {
            return Err(StaleRefLease.into());
        }
        finish_git_output(output, "git push to Scope request ref failed")
    })
}

pub(crate) fn clone_with_bearer(
    remote_url: &str,
    bearer: Bearer<'_>,
    destination: Option<&Path>,
) -> anyhow::Result<()> {
    let output = GitAuth::new(remote_url, bearer)
        .clone_repo(destination)?
        .output()
        .context("run authenticated Scope git clone")?;
    finish_git_output(output, "git clone from Scope failed")
}

pub(crate) fn fetch_scope_remote_refs_with_bearer(
    repo: &GitRepo,
    destination: &str,
    remote: &str,
    bearer: Bearer<'_>,
) -> anyhow::Result<()> {
    with_git_retries(|| {
        let output = GitAuth::new(destination, bearer)
            .fetch_remote(remote)?
            .current_dir(&repo.root)
            .output()
            .context("fetch Scope refs")?;
        finish_git_output(output, "git fetch from Scope failed")
    })
}

fn fetch_refspecs_output(
    repo: &GitRepo,
    destination: &str,
    refspecs: &[String],
    bearer: Bearer<'_>,
) -> anyhow::Result<Output> {
    GitAuth::new(destination, bearer)
        .fetch(refspecs)?
        .current_dir(&repo.root)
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
        finish_git_output(output, "git fetch from Scope failed")
    })
}

pub(crate) fn fetch_scope_ref_with_bearer(
    repo: &GitRepo,
    destination: &str,
    (source, tracking): (&str, &str),
    bearer: Bearer<'_>,
) -> anyhow::Result<Option<String>> {
    let refspecs = [format!("+{source}:{tracking}")];
    let found = with_git_retries(|| {
        let output = fetch_refspecs_output(repo, destination, &refspecs, bearer)?;
        if !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains("couldn't find remote ref")
        {
            return Ok(false);
        }
        finish_git_output(output, "git fetch from Scope failed").map(|()| true)
    })?;
    if !found {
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
        let mut command = GitAuth::new(destination, bearer).fetch_branch(remote, branch)?;
        command.current_dir(&repo.root);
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
        finish_git_output(output, failure)
    })
}

pub(super) struct GitAuth<'a> {
    pub(super) url: &'a str,
    pub(super) bearer: Bearer<'a>,
    pub(super) inherited: usize,
}

impl<'a> GitAuth<'a> {
    fn new(url: &'a str, bearer: Bearer<'a>) -> Self {
        let inherited = env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        Self {
            url,
            bearer,
            inherited,
        }
    }

    fn command(&self, extra_headers: &[String]) -> anyhow::Result<Command> {
        let authorization = format!("Authorization: Bearer {}", self.bearer.current()?);
        let headers = std::iter::once(&authorization).chain(extra_headers);
        let mut command = Command::new("git");
        command
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_CONFIG_COUNT",
                (self.inherited + 1 + extra_headers.len()).to_string(),
            );
        for (index, header) in (self.inherited..).zip(headers) {
            command
                .env(
                    format!("GIT_CONFIG_KEY_{index}"),
                    format!("http.{}.extraHeader", self.url),
                )
                .env(format!("GIT_CONFIG_VALUE_{index}"), header);
        }
        Ok(command)
    }

    pub(super) fn push(
        &self,
        commit_oid: &str,
        refname: &str,
        expected_oid: &str,
        extra_headers: &[String],
    ) -> anyhow::Result<Command> {
        let mut command = self.command(extra_headers)?;
        command
            .args(["-c", "push.recurseSubmodules=no", "push"])
            .arg(format!("--force-with-lease={refname}:{expected_oid}"))
            .arg(self.url)
            .arg(format!("{commit_oid}:{refname}"));
        Ok(command)
    }

    pub(super) fn clone_repo(&self, destination: Option<&Path>) -> anyhow::Result<Command> {
        let mut command = self.command(&[])?;
        command.args(["clone", self.url]);
        if let Some(destination) = destination {
            command.arg(destination.to_string_lossy().as_ref());
        }
        Ok(command)
    }

    fn fetch_command(&self) -> anyhow::Result<Command> {
        let mut command = self.command(&[])?;
        command.args(["-c", "protocol.version=2", "fetch"]);
        Ok(command)
    }

    pub(super) fn fetch_remote(&self, remote: &str) -> anyhow::Result<Command> {
        let mut command = self.fetch_command()?;
        command.args(["--prune", remote]);
        Ok(command)
    }

    fn fetch(&self, refspecs: &[String]) -> anyhow::Result<Command> {
        let mut command = self.fetch_command()?;
        command.args(["--no-tags", self.url]).args(refspecs);
        Ok(command)
    }

    pub(super) fn fetch_branch(&self, remote: &str, branch: &str) -> anyhow::Result<Command> {
        self.fetch(&[format!(
            "+refs/heads/{branch}:refs/remotes/{remote}/{branch}"
        )])
    }
}

fn finish_git_output(output: Output, failure: &str) -> anyhow::Result<()> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(crate::error::CliError::git_failure(failure, stderr).into());
    }
    Ok(())
}
