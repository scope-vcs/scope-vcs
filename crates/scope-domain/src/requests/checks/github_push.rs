use super::RequestCheckEvaluation;
use crate::{
    github::connection::GitHubConnection,
    requests::{Request, RequestState},
};
use serde::{Deserialize, Serialize};

const REQUEST_BRANCH_PREFIX: &str = "scope/requests/";
const MAIN_BRANCH: &str = "main";
const RETRY_DELAYS_SECS: [u64; 4] = [30, 2 * 60, 10 * 60, 30 * 60];
const WORKFLOWS_DIRECTORY: &str = ".github/workflows/";
const ACTIONS_DIRECTORY: &str = ".github/actions/";
const BUILD_SCRIPT_DIRECTORIES: &[&str] = &[".githooks/", "scripts/"];
const BUILD_SCRIPT_FILES: &[&str] = &[
    "build.rs",
    "cargo.toml",
    "package.json",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    "pnpm-workspace.yaml",
    "setup.py",
    "pyproject.toml",
    "noxfile.py",
    "tox.ini",
    "makefile",
    "gnumakefile",
    "justfile",
    "cmakelists.txt",
    "dockerfile",
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
    "rakefile",
    "taskfile.yml",
    "taskfile.yaml",
    "build",
    "build.bazel",
    "workspace",
    "workspace.bazel",
    "module.bazel",
    "flake.nix",
    "shell.nix",
    "default.nix",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "pom.xml",
];
const BUILD_SCRIPT_EXTENSIONS: &[&str] = &[".sh", ".bash", ".ps1", ".bat", ".cmd"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubBranch {
    Request(String),
    Main,
}

pub const GITHUB_MAIN_DIVERGED_MESSAGE: &str = "GitHub main has commits Scope does not have. \
    Bring them into Scope main, or remove them from GitHub, before Scope publishes main again.";

impl GitHubBranch {
    pub fn parse(branch: &str) -> Option<Self> {
        if branch == MAIN_BRANCH {
            return Some(Self::Main);
        }
        branch
            .strip_prefix(REQUEST_BRANCH_PREFIX)
            .filter(|request_id| !request_id.is_empty() && !request_id.contains('/'))
            .map(|request_id| Self::Request(request_id.to_string()))
    }

    pub fn name(&self) -> String {
        match self {
            Self::Request(request_id) => format!("{REQUEST_BRANCH_PREFIX}{request_id}"),
            Self::Main => MAIN_BRANCH.to_string(),
        }
    }

    pub fn owned_by_scope(&self) -> bool {
        !matches!(self, Self::Main)
    }

    pub fn git_ref(&self) -> String {
        format!("refs/heads/{}", self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHubPushState {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubPushDestination {
    pub installation_id: u64,
    pub github_repository_id: u64,
    pub github_full_name: String,
}

impl GitHubPushDestination {
    pub fn of(connection: &GitHubConnection) -> Self {
        Self {
            installation_id: connection.installation_id,
            github_repository_id: connection.github_repository_id,
            github_full_name: connection.github_full_name.clone(),
        }
    }

    pub fn for_main_publication(connection: &GitHubConnection) -> Option<Self> {
        (connection.publishes_main && connection.is_connected()).then(|| Self::of(connection))
    }

    pub fn is_connected_through(&self, connection: &GitHubConnection) -> bool {
        connection.is_connected()
            && connection.installation_id == self.installation_id
            && connection.github_repository_id == self.github_repository_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubPush {
    pub id: String,
    pub repo_id: String,
    pub branch: GitHubBranch,
    pub target_oid: Option<String>,
    pub destination: GitHubPushDestination,
    pub state: GitHubPushState,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub updated_at_unix: u64,
}

impl GitHubPush {
    pub fn delivered_at(&self, head_oid: &str) -> Option<u64> {
        (self.state == GitHubPushState::Succeeded && self.target_oid.as_deref() == Some(head_oid))
            .then_some(self.updated_at_unix)
    }

    pub fn sends_head(&self) -> bool {
        self.target_oid.is_some()
            && matches!(
                self.state,
                GitHubPushState::Queued | GitHubPushState::Running
            )
    }

    pub fn delivered_head(&self) -> Option<&str> {
        (self.state == GitHubPushState::Succeeded)
            .then_some(self.target_oid.as_deref())
            .flatten()
    }
}

pub fn main_publication_contains_merge<E>(
    request: &Request,
    published_main_contains: impl FnOnce(&str) -> Result<bool, E>,
) -> Result<bool, E> {
    match (
        request.state(),
        request.lifecycle.merged_main_oid.as_deref(),
    ) {
        (RequestState::Merged, Some(merged_main_oid)) => published_main_contains(merged_main_oid),
        _ => Ok(false),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubPushFailure {
    Retryable,
    RateLimited { reset_at_unix: u64 },
    Permanent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubPushNextAttempt {
    Counted { at_unix: u64 },
    AfterRateLimit { at_unix: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubPushResult {
    Succeeded,
    Failed {
        error: String,
        next_attempt: Option<GitHubPushNextAttempt>,
    },
}

impl GitHubPushResult {
    pub fn failed(
        push: &GitHubPush,
        error: String,
        failure: GitHubPushFailure,
        now_unix: u64,
    ) -> Self {
        let next_attempt = match failure {
            GitHubPushFailure::Retryable => github_retry_at(push.attempts, now_unix)
                .map(|at_unix| GitHubPushNextAttempt::Counted { at_unix }),
            GitHubPushFailure::RateLimited { reset_at_unix } => {
                Some(GitHubPushNextAttempt::AfterRateLimit {
                    at_unix: reset_at_unix.max(now_unix.saturating_add(1)),
                })
            }
            GitHubPushFailure::Permanent => None,
        };
        Self::Failed {
            error,
            next_attempt,
        }
    }
}

pub fn github_retry_at(attempts: u32, now_unix: u64) -> Option<u64> {
    let index = usize::try_from(attempts.checked_sub(1)?).ok()?;
    RETRY_DELAYS_SECS
        .get(index)
        .map(|delay| now_unix.saturating_add(*delay))
}

pub fn github_recheck_at(waiting_since_unix: u64, now_unix: u64) -> u64 {
    let (shortest, longest) = (RETRY_DELAYS_SECS[0], RETRY_DELAYS_SECS[3]);
    let waited = now_unix.saturating_sub(waiting_since_unix);
    now_unix.saturating_add(waited.clamp(shortest, longest))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubPushStatus {
    AwaitingApproval,
    Sending { last_error: Option<String> },
    Sent,
    Failed { error: String },
}

impl GitHubPushStatus {
    pub fn for_evaluation(
        evaluation: &RequestCheckEvaluation,
        push: Option<&GitHubPush>,
    ) -> Option<Self> {
        let push = push.filter(|push| push.target_oid.as_deref() == Some(&evaluation.tested_oid));
        let Some(push) = push else {
            return (evaluation.awaits_approval() && evaluation.asks_github())
                .then_some(Self::AwaitingApproval);
        };
        Some(match push.state {
            GitHubPushState::Queued | GitHubPushState::Running => Self::Sending {
                last_error: push.last_error.clone(),
            },
            GitHubPushState::Succeeded => Self::Sent,
            GitHubPushState::Failed => Self::Failed {
                error: push
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "The push to GitHub failed.".to_string()),
            },
        })
    }
}

pub fn changes_github_workflows<'a>(paths: impl IntoIterator<Item = &'a str>) -> bool {
    paths.into_iter().any(|path| {
        let path = path.trim_start_matches('/');
        path.starts_with(WORKFLOWS_DIRECTORY)
            || [".github", ".github/workflows"].contains(&path.trim_end_matches('/'))
    })
}

pub fn changes_build_scripts<'a>(paths: impl IntoIterator<Item = &'a str>) -> bool {
    paths.into_iter().any(is_build_script_path)
}

fn is_build_script_path(path: &str) -> bool {
    let path = path.trim_start_matches('/').trim_end_matches('/');
    if path.is_empty() {
        return false;
    }
    if path.starts_with(ACTIONS_DIRECTORY) || path == ".github/actions" {
        return true;
    }
    if matches!(path, ".cargo/config" | ".cargo/config.toml")
        || path.ends_with("/.cargo/config")
        || path.ends_with("/.cargo/config.toml")
    {
        return true;
    }
    if BUILD_SCRIPT_DIRECTORIES
        .iter()
        .any(|dir| path.starts_with(dir) || path == dir.trim_end_matches('/'))
    {
        return true;
    }
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let lower = file_name.to_ascii_lowercase();
    if BUILD_SCRIPT_FILES.contains(&lower.as_str()) || lower.starts_with("dockerfile.") {
        return true;
    }
    BUILD_SCRIPT_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext) && lower.len() > ext.len())
}
