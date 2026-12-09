use crate::github::{
    workflow_jobs::{GitHubJobLogState, GitHubWorkflowJob},
    workflow_runs::GitHubWorkflowRun,
};

pub const GITHUB_WORKFLOW_RETENTION_SECS: u64 = 30 * 24 * 60 * 60;
pub const GITHUB_WORKFLOW_RUN_LIMIT_SECS: u64 = 35 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubWorkflowRunRetention {
    Keep,
    ExpireContent,
    Delete,
}

impl GitHubWorkflowRun {
    pub fn finished_by_unix(&self) -> u64 {
        if self.is_completed() {
            self.updated_at_unix
        } else {
            self.updated_at_unix
                .saturating_add(GITHUB_WORKFLOW_RUN_LIMIT_SECS)
        }
    }

    pub fn retention_over(&self, now_unix: u64) -> bool {
        retention_over(self.finished_by_unix(), now_unix)
    }

    pub fn retention(
        &self,
        tested_by_open_request: bool,
        now_unix: u64,
    ) -> GitHubWorkflowRunRetention {
        match (self.retention_over(now_unix), tested_by_open_request) {
            (false, _) => GitHubWorkflowRunRetention::Keep,
            (true, true) => GitHubWorkflowRunRetention::ExpireContent,
            (true, false) => GitHubWorkflowRunRetention::Delete,
        }
    }
}

impl GitHubWorkflowJob {
    pub fn finished_by_unix(&self) -> Option<u64> {
        if self.is_completed() {
            self.completed_at_unix
        } else {
            self.started_at_unix
                .map(|started| started.saturating_add(GITHUB_WORKFLOW_RUN_LIMIT_SECS))
        }
    }

    pub fn retention_over(&self, run: Option<&GitHubWorkflowRun>, now_unix: u64) -> bool {
        match run {
            Some(run) => run.retention_over(now_unix),
            None => self
                .finished_by_unix()
                .is_some_and(|finished| retention_over(finished, now_unix)),
        }
    }

    pub fn expire_content(&mut self) -> Option<GitHubJobLogState> {
        let ran = self.ran();
        self.steps.clear();
        ran.then_some(GitHubJobLogState::Expired)
    }
}

pub fn github_workflow_retention_cutoff(now_unix: u64) -> Option<u64> {
    now_unix.checked_sub(GITHUB_WORKFLOW_RETENTION_SECS)
}

fn retention_over(finished_by_unix: u64, now_unix: u64) -> bool {
    finished_by_unix.saturating_add(GITHUB_WORKFLOW_RETENTION_SECS) <= now_unix
}
