use super::GitHubApp;
use crate::{
    error::ApiError,
    git::command::{git_process_output, truncated_git_stderr},
};
use base64::Engine;
use scope_git_process::ProcessLimits;
use std::{path::Path, process::Command, time::Duration};

const PUSH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) enum GitHubPublishFailure {
    Diverged,
    Refused(String),
    Failed(String),
}

pub(crate) struct GitHubPushRemote {
    url: String,
    authorization: String,
}

impl GitHubApp {
    pub(crate) fn push_remote(
        &self,
        full_name: &str,
        installation_token: &str,
    ) -> GitHubPushRemote {
        let credentials = base64::engine::general_purpose::STANDARD
            .encode(format!("x-access-token:{installation_token}"));
        GitHubPushRemote {
            url: format!("{}/{full_name}.git", self.git_url),
            authorization: format!("Authorization: Basic {credentials}"),
        }
    }
}

impl GitHubPushRemote {
    pub(crate) fn push(&self, repo: &Path, oid: &str, git_ref: &str) -> Result<(), String> {
        self.run(repo, &format!("{oid}:{git_ref}"))
    }

    pub(crate) fn publish(
        &self,
        repo: &Path,
        oid: &str,
        git_ref: &str,
    ) -> Result<(), GitHubPublishFailure> {
        let refspec = format!("{oid}:{git_ref}");
        self.git(repo, &["push", "--porcelain", &self.url, &refspec])
            .map_err(|error| {
                let refused = format!("GitHub refused the push: {error}");
                if error.contains("[rejected]") {
                    GitHubPublishFailure::Diverged
                } else if error.contains("[remote rejected]") {
                    GitHubPublishFailure::Refused(refused)
                } else {
                    GitHubPublishFailure::Failed(refused)
                }
            })
    }

    pub(crate) fn delete(&self, git_ref: &str) -> Result<(), String> {
        let scratch = tempfile::tempdir()
            .map_err(|error| format!("could not prepare the branch deletion: {error}"))?;
        self.git(scratch.path(), &["init", "--quiet", "--bare", "."])?;
        match self.run(scratch.path(), &format!(":{git_ref}")) {
            Err(error) if error.contains("remote ref does not exist") => Ok(()),
            result => result,
        }
    }

    fn run(&self, repo: &Path, refspec: &str) -> Result<(), String> {
        self.git(
            repo,
            &["push", "--force", "--porcelain", &self.url, refspec],
        )
        .map_err(|error| format!("GitHub refused the push: {error}"))
    }

    fn git(&self, repo: &Path, args: &[&str]) -> Result<(), String> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_CONFIG_COUNT", "3")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", &self.authorization)
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env("GIT_CONFIG_VALUE_1", "")
            .env("GIT_CONFIG_KEY_2", "push.negotiate")
            .env(
                "GIT_CONFIG_VALUE_2",
                repo.join("shallow").is_file().to_string(),
            );
        let output = git_process_output(&mut command, None, ProcessLimits::new(PUSH_TIMEOUT))
            .map_err(ApiError::into_operator_diagnostic)?;
        if output.status.success() {
            return Ok(());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let rejected = stdout
            .lines()
            .filter(|line| line.starts_with('!'))
            .collect::<Vec<_>>()
            .join("; ");
        let stderr = truncated_git_stderr(&output.stderr);
        Err([rejected.trim(), stderr.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("; "))
    }
}
