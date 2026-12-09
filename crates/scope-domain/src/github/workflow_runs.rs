use crate::requests::{GitHubBranch, GitHubCheckConclusion, GitHubCheckStatus};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWorkflowRun {
    pub github_run_id: u64,
    pub workflow_name: String,
    pub head_branch: Option<String>,
    pub head_oid: String,
    pub event: String,
    pub status: GitHubCheckStatus,
    pub conclusion: Option<GitHubCheckConclusion>,
    pub html_url: String,
    pub check_suite_id: Option<u64>,
    pub run_started_at_unix: Option<u64>,
    pub run_attempt: u32,
    pub updated_at_unix: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitHubWorkflowRunProgress {
    pub run_attempt: u32,
    pub stage: u8,
    pub updated_at_unix: u64,
}

impl GitHubWorkflowRun {
    pub(crate) fn scope_branch(&self) -> Option<GitHubBranch> {
        self.head_branch.as_deref().and_then(GitHubBranch::parse)
    }

    pub fn request_id(&self) -> Option<String> {
        match self.scope_branch()? {
            GitHubBranch::Request(request_id) => Some(request_id),
            GitHubBranch::Main => None,
        }
    }

    pub fn listed_at_unix(&self) -> u64 {
        self.run_started_at_unix.unwrap_or(self.updated_at_unix)
    }

    pub fn is_completed(&self) -> bool {
        self.status == GitHubCheckStatus::Completed
    }

    pub fn progress(&self) -> GitHubWorkflowRunProgress {
        GitHubWorkflowRunProgress {
            run_attempt: self.run_attempt,
            stage: self.status.stage(),
            updated_at_unix: self.updated_at_unix,
        }
    }

    pub fn completes_after(&self, previous: Option<GitHubWorkflowRunProgress>) -> bool {
        self.is_completed()
            && previous.is_none_or(|previous| {
                (previous.run_attempt, previous.stage) < (self.run_attempt, self.status.stage())
            })
    }
}
