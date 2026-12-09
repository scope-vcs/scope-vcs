use crate::{
    github::connection::GitHubRepositoryVisibility,
    github::workflow_runs::GitHubWorkflowRun,
    repository::access::RepositoryAccess,
    requests::{GitHubCheckConclusion, GitHubCheckStatus, github_retry_at},
    views::Views,
};
use serde::{Deserialize, Serialize};

pub const GITHUB_JOBS_READ_INTERVAL_SECS: u64 = 30;
pub const GITHUB_JOB_LOG_LIMIT_BYTES: usize = 1024 * 1024;
const GITHUB_JOB_LOG_PUBLISH_GRACE_SECS: u64 = 10 * 60;
const GITHUB_UNFINISHED_JOBS_GIVE_UP_SECS: u64 = 10 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWorkflowJob {
    pub github_job_id: u64,
    pub github_run_id: u64,
    pub run_attempt: u32,
    pub name: String,
    pub status: GitHubCheckStatus,
    pub conclusion: Option<GitHubCheckConclusion>,
    pub started_at_unix: Option<u64>,
    pub completed_at_unix: Option<u64>,
    pub html_url: String,
    pub steps: Vec<GitHubWorkflowStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubWorkflowStep {
    pub number: u32,
    pub name: String,
    pub status: GitHubCheckStatus,
    pub conclusion: Option<GitHubCheckConclusion>,
    pub started_at_unix: Option<u64>,
    pub completed_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitHubWorkflowJobProgress {
    pub stage: u8,
    pub steps_completed: u32,
    pub steps_started: u32,
}

impl GitHubWorkflowJob {
    pub fn is_completed(&self) -> bool {
        self.status == GitHubCheckStatus::Completed
    }

    pub fn ran(&self) -> bool {
        self.conclusion != Some(GitHubCheckConclusion::Skipped) && !self.steps.is_empty()
    }

    pub fn has_readable_log(&self) -> bool {
        self.is_completed() && self.ran()
    }

    pub fn log_is_read_when_it_finishes(&self) -> bool {
        self.has_readable_log()
            && matches!(
                self.conclusion,
                Some(GitHubCheckConclusion::Failure | GitHubCheckConclusion::TimedOut)
            )
    }

    pub fn failed(&self) -> bool {
        self.conclusion
            .is_some_and(GitHubCheckConclusion::is_failure)
    }

    pub fn missing_log_is_final(&self, now_unix: u64) -> bool {
        self.completed_at_unix.is_some_and(|completed_at_unix| {
            now_unix >= completed_at_unix.saturating_add(GITHUB_JOB_LOG_PUBLISH_GRACE_SECS)
        })
    }

    pub fn progress(&self) -> GitHubWorkflowJobProgress {
        let reached = |stage: u8| {
            let steps = self
                .steps
                .iter()
                .filter(|step| step.status.stage() >= stage);
            u32::try_from(steps.count()).unwrap_or(u32::MAX)
        };
        GitHubWorkflowJobProgress {
            stage: self.status.stage(),
            steps_completed: reached(2),
            steps_started: reached(1),
        }
    }
}

pub fn github_opening_job<'a>(
    run: &GitHubWorkflowRun,
    jobs: &'a [GitHubWorkflowJob],
) -> Option<&'a GitHubWorkflowJob> {
    jobs.iter()
        .find(|job| job.failed())
        .or_else(|| {
            jobs.iter()
                .find(|job| !run.is_completed() && job.status == GitHubCheckStatus::InProgress)
        })
        .or_else(|| jobs.first())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitHubJobsRead {
    pub run_attempt: u32,
    pub read_at_unix: u64,
}

pub fn github_jobs_need_read(
    run: &GitHubWorkflowRun,
    last_read: Option<GitHubJobsRead>,
    jobs: &[GitHubWorkflowJob],
    now_unix: u64,
) -> bool {
    if run.retention_over(now_unix) {
        return false;
    }
    let Some(read) = last_read.filter(|read| read.run_attempt == run.run_attempt) else {
        return true;
    };
    let interval_passed = now_unix
        >= read
            .read_at_unix
            .saturating_add(GITHUB_JOBS_READ_INTERVAL_SECS);
    if !run.is_completed() || jobs.is_empty() {
        return interval_passed;
    }
    let finished_since_read = read.read_at_unix < run.updated_at_unix;
    if jobs.iter().all(GitHubWorkflowJob::is_completed) {
        return finished_since_read;
    }
    finished_since_read
        || (interval_passed
            && now_unix
                < run
                    .updated_at_unix
                    .saturating_add(GITHUB_UNFINISHED_JOBS_GIVE_UP_SECS))
}

pub fn github_jobs_not_read_yet(
    run: &GitHubWorkflowRun,
    last_read: Option<GitHubJobsRead>,
    has_jobs: bool,
    connected: bool,
    read_queued: bool,
    now_unix: u64,
) -> bool {
    connected
        && !has_jobs
        && !run.retention_over(now_unix)
        && (read_queued || !last_read.is_some_and(|read| read.run_attempt == run.run_attempt))
}

pub fn github_jobs_retry_at(attempts: u32, now_unix: u64) -> u64 {
    github_retry_at(attempts.clamp(1, 4), now_unix).unwrap_or(now_unix.saturating_add(30 * 60))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubJobLogState {
    Kept(GitHubJobLog),
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubJobLog {
    pub text: String,
    pub truncated: bool,
}

impl GitHubJobLog {
    pub fn from_tail(tail: &[u8], truncated: bool) -> Self {
        let start = tail.len().saturating_sub(GITHUB_JOB_LOG_LIMIT_BYTES);
        let truncated = truncated || start > 0;
        let mut kept = &tail[start..];
        if truncated && let Some(newline) = kept.iter().position(|byte| *byte == b'\n') {
            kept = &kept[newline + 1..];
        }
        Self {
            text: String::from_utf8_lossy(kept).replace('\0', ""),
            truncated,
        }
    }
}

pub fn github_run_visible(
    access: &RepositoryAccess,
    views: &Views,
    github_visibility: GitHubRepositoryVisibility,
    request_visible: bool,
) -> bool {
    access.ensure_run_reader(views).is_ok()
        || (request_visible && github_visibility != GitHubRepositoryVisibility::Private)
}
