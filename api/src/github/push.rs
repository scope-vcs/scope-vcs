use super::GitHubApp;
use crate::{
    error::ApiError,
    git::{
        MAX_TRANSFER_MEMORY_BYTES,
        command::{TOO_MUCH_MEMORY, cancellable_git_process_output, truncated_git_stderr},
    },
};
use base64::Engine;
use scope_domain::{github::main_sync::GITHUB_FETCH_TOO_LARGE_MESSAGE, requests::GitHubBranch};
use scope_git_process::{ProcessCancellation, ProcessLimits, limit_file_size};
use scope_postgres::db::GitHubMergeParents;
use std::{path::Path, process::Command, time::Duration};

pub(crate) const GITHUB_MAIN_REF: &str = "refs/scope/github-main";
const PUSH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) const MAX_MAIN_FETCH_BYTES: u64 = 1024 * 1024 * 1024;

pub(crate) enum GitHubFetchFailure {
    TooLarge(&'static str),
    Failed(String),
}

pub(crate) enum GitHubPublishFailure {
    Diverged,
    Refused(String),
    Failed(String),
}

pub(crate) struct GitHubPushRemote {
    url: String,
    authorization: String,
    cancellation: ProcessCancellation,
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
            cancellation: ProcessCancellation::new(),
        }
    }
}

impl GitHubPushRemote {
    pub(crate) fn stopped_by(mut self, cancellation: &ProcessCancellation) -> Self {
        self.cancellation = cancellation.clone();
        self
    }

    pub(crate) fn push(&self, repo: &Path, oid: &str, git_ref: &str) -> Result<(), String> {
        self.run(repo, &format!("{oid}:{git_ref}"))
    }

    pub(crate) fn fetch_merge_parents(
        &self,
        repo: &Path,
        parents: &mut GitHubMergeParents,
    ) -> Result<(), String> {
        if !parents
            .iter()
            .all(|(_, oid)| oid.len() == 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Invalid GitHub request commit".to_string());
        }
        let present = |oid: &str| self.git(repo, &["cat-file", "-e", oid]).is_ok();
        loop {
            let missing = parents
                .iter()
                .map(|(_, oid)| oid.as_str())
                .filter(|oid| !present(oid))
                .collect::<Vec<_>>();
            if missing.is_empty() {
                break;
            }
            let mut args = vec![
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "--depth=1",
                "--filter=tree:0",
                &self.url,
            ];
            args.extend(missing);
            let Err(error) = self.git(repo, &args) else {
                break;
            };
            let count = parents.len();
            parents.retain(|(_, oid)| {
                !error.contains(&format!("not our ref {oid}"))
                    && !error.contains(&format!("unadvertised object {oid}"))
            });
            if count == parents.len() {
                return Err(error);
            }
            tracing::warn!(
                "GitHub no longer has a reviewed commit; publishing without that parent"
            );
        }
        Ok(())
    }

    pub(crate) fn fetch_main(
        &self,
        repo: &Path,
        shared: Option<&str>,
        max_bytes: u64,
    ) -> Result<bool, GitHubFetchFailure> {
        let refspec = format!("+{}:{GITHUB_MAIN_REF}", GitHubBranch::Main.git_ref());
        let mut args = vec![
            "-c",
            "fetch.unpackLimit=1",
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
        ];
        match shared {
            None => args.push("--depth=1"),
            Some(shared) => {
                let tree = format!("{shared}^{{tree}}");
                if self.git(repo, &["cat-file", "-e", &tree]).is_err() {
                    args.push("--refetch");
                }
            }
        }
        args.extend([self.url.as_str(), refspec.as_str()]);
        match self.output(repo, &args, Some(max_bytes)) {
            Ok(_) => Ok(true),
            Err(error) if error.contains("couldn't find remote ref") => Ok(false),
            Err(error) if error.contains("File too large") => {
                Err(GitHubFetchFailure::TooLarge(GITHUB_FETCH_TOO_LARGE_MESSAGE))
            }
            Err(error) if error == TOO_MUCH_MEMORY => {
                Err(GitHubFetchFailure::TooLarge(TOO_MUCH_MEMORY))
            }
            Err(error) => Err(GitHubFetchFailure::Failed(error)),
        }
    }

    pub(crate) fn main_scope_builds_on(
        &self,
        repo: &Path,
        (known, oid): (&str, &str),
    ) -> Result<Option<String>, String> {
        let main = GitHubBranch::Main.git_ref();
        let listed = self.output(repo, &["ls-remote", &self.url, &main], None)?;
        let Some(tip) = listed.lines().find_map(|line| {
            let (tip, name) = line.split_once('\t')?;
            (name == main).then_some(tip)
        }) else {
            return Ok(None);
        };
        if tip != known {
            if self.git(repo, &["cat-file", "-e", known]).is_err() {
                return Ok(None);
            }
            let range = format!("{known}..{oid}");
            let added = self.output(repo, &["rev-list", "--ancestry-path", &range], None)?;
            if !added.lines().any(|commit| commit == tip) {
                return Ok(None);
            }
        }
        Ok(Some(tip.to_string()))
    }

    pub(crate) fn publish(
        &self,
        repo: &Path,
        oid: &str,
        git_ref: &str,
        expected: Option<&str>,
    ) -> Result<(), GitHubPublishFailure> {
        let refspec = format!("{oid}:{git_ref}");
        let lease = expected.map(|tip| format!("--force-with-lease={git_ref}:{tip}"));
        let mut args = vec!["push", "--porcelain"];
        args.extend(lease.as_deref());
        args.extend([self.url.as_str(), refspec.as_str()]);
        self.git(repo, &args).map_err(|error| {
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
        self.output(repo, args, None).map(drop)
    }

    fn output(
        &self,
        repo: &Path,
        args: &[&str],
        max_file_bytes: Option<u64>,
    ) -> Result<String, String> {
        let mut command = Command::new("sh");
        let max_kib = MAX_TRANSFER_MEMORY_BYTES / 1024;
        let limited = format!(r#"ulimit -d {max_kib}; exec git "$@""#);
        command.args(["-c", &limited, "--"]);
        if let Some(max_bytes) = max_file_bytes {
            limit_file_size(&mut command, max_bytes);
        }
        command
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_CONFIG_COUNT", "4")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", &self.authorization)
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env("GIT_CONFIG_VALUE_1", "")
            .env("GIT_CONFIG_KEY_2", "push.negotiate")
            .env(
                "GIT_CONFIG_VALUE_2",
                repo.join("shallow").is_file().to_string(),
            )
            .env("GIT_CONFIG_KEY_3", "pack.threads")
            .env("GIT_CONFIG_VALUE_3", "4");
        let limits =
            ProcessLimits::new(PUSH_TIMEOUT).with_max_memory_bytes(MAX_TRANSFER_MEMORY_BYTES);
        let output = cancellable_git_process_output(&mut command, None, limits, &self.cancellation)
            .map_err(ApiError::into_operator_diagnostic)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            return Ok(stdout.into_owned());
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::command::run_git;

    #[cfg(target_os = "linux")]
    #[test]
    fn programs_git_starts_at_once_to_reach_github_get_the_memory_limit() {
        let folder = tempfile::tempdir().unwrap();
        let remote = GitHubPushRemote {
            url: String::new(),
            authorization: String::new(),
            cancellation: ProcessCancellation::new(),
        };
        let limit = ["-c", "alias.limit=!ulimit -d", "limit"];
        let limit = remote.output(folder.path(), &limit, None).unwrap();
        let expected = MAX_TRANSFER_MEMORY_BYTES / 1024;
        assert_eq!(limit.trim(), expected.to_string());
    }

    #[test]
    fn a_fetch_of_many_small_files_stops_at_the_size_limit() {
        let (github, scope) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let git = |repo: &Path, args: &[&str]| run_git(Some(repo), args, "prepare").unwrap();
        git(github.path(), &["init", "--quiet", "-b", "main", "."]);
        for index in 0..8 {
            let mut bytes = vec![0; 32 * 1024];
            getrandom::fill(&mut bytes).unwrap();
            std::fs::write(github.path().join(index.to_string()), bytes).unwrap();
        }
        git(github.path(), &["add", "-A"]);
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.test"];
        git(
            github.path(),
            &[&identity[..], &["commit", "-m", "files"]].concat(),
        );
        git(scope.path(), &["init", "--quiet", "--bare", "."]);
        let remote = GitHubPushRemote {
            url: github.path().display().to_string(),
            authorization: String::new(),
            cancellation: ProcessCancellation::new(),
        };
        let fetch = |max_bytes| remote.fetch_main(scope.path(), None, max_bytes);
        assert!(matches!(
            fetch(128 * 1024),
            Err(GitHubFetchFailure::TooLarge(_))
        ));
        assert!(matches!(fetch(1024 * 1024), Ok(true)));
    }
}
