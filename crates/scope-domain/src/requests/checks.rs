use super::{Request, RequestState, limits::validate_required};
use crate::requests::validate_git_oid;
use crate::views::{ViewId, Views};
use crate::{error::DomainError, github::connection::PRIVATE_REQUESTS_WITHHELD_MESSAGE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod context;
mod github;
mod github_pull_request;
mod github_push;
mod planning;
mod reviewer;
mod tested_commit;
pub use context::RequestCheckContext;
pub use github::{
    GITHUB_WORKFLOWS_START_WITHIN_SECS, GitHubCheckConclusion, GitHubCheckResults, GitHubCheckRun,
    GitHubCheckStatus, NO_GITHUB_WORKFLOWS_STARTED,
};
pub use github_pull_request::{
    GITHUB_MERGE_PENDING_MESSAGE, GitHubBranchDeletion, GitHubHeadRead, GitHubMainContainment,
    GitHubMergeOutlook, GitHubPullRequest, GitHubPullRequestHead, GitHubPullRequestIntent,
    GitHubPullRequestJobState, GitHubPullRequestMerge, GitHubPullRequestObservation,
    GitHubPullRequestObservedState, GitHubPullRequestState, GitHubPullRequestStatus,
    GitHubPullRequestStatusState, GitHubPullRequestStep, GitHubPullRequestsBasedOnBranch,
    GitHubReviewRequest, OpenedGitHubPullRequest, carrier_may_change, carrier_pull_request_base,
    carrier_text_digest, carries_private_request, closes_carrier_pull_request, may_carry_on_github,
    retains_request_branch_for_carrier, review_delivery_belongs_to_request,
    review_request_comment_body, review_request_marker,
};
pub use github_push::{
    GITHUB_MAIN_DIVERGED_MESSAGE, GitHubBranch, GitHubPush, GitHubPushDestination,
    GitHubPushFailure, GitHubPushNextAttempt, GitHubPushResult, GitHubPushState, GitHubPushStatus,
    changes_build_scripts, changes_github_workflows, github_recheck_at, github_retry_at,
    main_publication_contains_merge,
};
pub use planning::{GitHubRequestChecks, RequestCheckPlan};
pub use reviewer::RequestCheckReviewer;
pub use tested_commit::{
    CheckCommitBase, GitHubCheckTarget, GitHubTestedCommit, PRIVATE_CODE_CONFLICT_MESSAGE,
    check_commit_message,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestCheckEvaluationState {
    NoChecks,
    AwaitingApproval,
    Started,
    ConfigurationError,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestCheck {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestCheckEvaluation {
    pub id: String,
    pub revision_id: String,
    pub base_version: u64,
    pub review_base_oid: String,
    pub github_repository_id: Option<u64>,
    pub request_id: String,
    pub head_oid: String,
    pub tested_oid: String,
    pub changes_github_workflows: Option<bool>,
    pub changes_build_scripts: Option<bool>,
    pub check_commit_base: Option<CheckCommitBase>,
    pub state: RequestCheckEvaluationState,
    pub message: Option<String>,
    pub checks: Vec<RequestCheck>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

impl RequestCheckEvaluation {
    pub fn no_checks(context: &RequestCheckContext, now_unix: u64) -> Result<Self, DomainError> {
        Self::new(
            context,
            RequestCheckEvaluationState::NoChecks,
            None,
            Vec::new(),
            now_unix,
        )
    }

    pub fn awaiting_approval(
        context: &RequestCheckContext,
        checks: Vec<RequestCheck>,
        now_unix: u64,
    ) -> Result<Self, DomainError> {
        if checks.is_empty() {
            return Err(DomainError::invalid_input(
                "checks awaiting approval must exist",
            ));
        }
        Self::new(
            context,
            RequestCheckEvaluationState::AwaitingApproval,
            None,
            checks,
            now_unix,
        )
    }

    pub fn started(
        context: &RequestCheckContext,
        checks: Vec<RequestCheck>,
        now_unix: u64,
    ) -> Result<Self, DomainError> {
        if checks.is_empty() {
            return Err(DomainError::invalid_input("started checks must exist"));
        }
        Self::new(
            context,
            RequestCheckEvaluationState::Started,
            None,
            checks,
            now_unix,
        )
    }

    pub fn configuration_error(
        context: &RequestCheckContext,
        message: impl Into<String>,
        now_unix: u64,
    ) -> Result<Self, DomainError> {
        let message = message.into();
        validate_required("configuration error message", &message)?;
        Self::new(
            context,
            RequestCheckEvaluationState::ConfigurationError,
            Some(message),
            Vec::new(),
            now_unix,
        )
    }

    pub fn approve(&mut self, now_unix: u64) -> Result<(), DomainError> {
        self.ensure_awaiting_approval()?;
        if now_unix < self.created_at_unix {
            return Err(DomainError::invalid_input(
                "request check approval cannot predate the evaluation",
            ));
        }
        self.state = RequestCheckEvaluationState::Started;
        self.updated_at_unix = now_unix;
        Ok(())
    }

    pub fn ensure_awaiting_approval(&self) -> Result<(), DomainError> {
        if self.state != RequestCheckEvaluationState::AwaitingApproval {
            return Err(DomainError::conflict("request CI is not awaiting approval"));
        }
        Ok(())
    }

    pub fn awaits_approval(&self) -> bool {
        self.state == RequestCheckEvaluationState::AwaitingApproval
    }

    pub fn asks_github(&self) -> bool {
        !self.checks.is_empty()
    }

    pub fn tests_check_commit(&self) -> bool {
        self.check_commit_base.is_some()
    }

    pub fn check_commit_is_current(&self, canonical_main_oid: Option<&str>) -> bool {
        self.check_commit_base
            .as_ref()
            .is_none_or(|base| Some(base.canonical_main_oid.as_str()) == canonical_main_oid)
    }

    pub fn needs_new_check_commit(&self, canonical_main_oid: Option<&str>) -> bool {
        self.state == RequestCheckEvaluationState::Started
            && !self.check_commit_is_current(canonical_main_oid)
    }

    pub fn tested_code_view(&self, views: &Views, request_view: ViewId) -> ViewId {
        if self.tests_check_commit() {
            views.full().clone()
        } else {
            request_view
        }
    }

    fn test_export(&mut self, oid: String) -> Result<(), DomainError> {
        validate_git_oid("request export", &oid)?;
        self.tested_oid = oid;
        Ok(())
    }

    fn test_check_commit(&mut self, oid: String, base: CheckCommitBase) -> Result<(), DomainError> {
        validate_git_oid("request check commit", &oid)?;
        if oid == self.head_oid {
            return Err(DomainError::invalid_input(
                "a check commit must differ from the head",
            ));
        }
        self.tested_oid = oid;
        self.check_commit_base = Some(base);
        Ok(())
    }

    fn new(
        context: &RequestCheckContext,
        state: RequestCheckEvaluationState,
        message: Option<String>,
        checks: Vec<RequestCheck>,
        now_unix: u64,
    ) -> Result<Self, DomainError> {
        let request_id = context.request_id.clone();
        let head_oid = context.head_oid.clone();
        validate_required("request id", &request_id)?;
        validate_git_oid("request check head", &head_oid)?;
        for check in &checks {
            validate_required("check name", &check.name)?;
        }
        let mut evaluation = Self {
            id: String::new(),
            revision_id: context.revision_id.clone(),
            base_version: context.base_version,
            review_base_oid: context.review_base_oid.clone(),
            github_repository_id: None,
            request_id,
            changes_github_workflows: None,
            changes_build_scripts: None,
            tested_oid: head_oid.clone(),
            check_commit_base: None,
            head_oid,
            state,
            message,
            checks,
            created_at_unix: now_unix,
            updated_at_unix: now_unix,
        };
        evaluation.renew_identity();
        Ok(evaluation)
    }

    pub fn context(&self) -> RequestCheckContext {
        RequestCheckContext {
            request_id: self.request_id.clone(),
            revision_id: self.revision_id.clone(),
            head_oid: self.head_oid.clone(),
            base_version: self.base_version,
            review_base_oid: self.review_base_oid.clone(),
        }
    }

    pub fn matches_request(&self, request: &Request) -> bool {
        self.request_id == request.id
            && request.change.as_ref().is_some_and(|change| {
                self.head_oid == change.head_oid
                    && self.base_version == change.base_version
                    && self.review_base_oid == change.base.review_base_oid()
            })
    }

    pub fn ensure_identity(&self) -> Result<(), DomainError> {
        let mut expected = self.clone();
        expected.renew_identity();
        if expected.id != self.id {
            return Err(DomainError::conflict(
                "request check identity does not match its evidence",
            ));
        }
        Ok(())
    }

    fn renew_identity(&mut self) {
        let mut digest = Sha256::new();
        for value in [
            &self.request_id,
            &self.revision_id,
            &self.head_oid,
            &self.review_base_oid,
            &self.tested_oid,
        ] {
            digest.update(value.as_bytes());
            digest.update([0]);
        }
        digest.update(self.github_repository_id.unwrap_or_default().to_be_bytes());
        if let Some(base) = &self.check_commit_base {
            digest.update(base.canonical_main_oid.as_bytes());
            digest.update([0]);
            digest.update(base.view_base_oid.as_bytes());
            digest.update([0]);
        }
        for check in &self.checks {
            digest.update(b"github\0");
            digest.update(check.name.as_bytes());
            digest.update([0]);
        }
        self.id = format!("evaluation_{}", hex::encode(digest.finalize()));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestChecksOutcome {
    Clear,
    NotEvaluated,
    AwaitingApproval,
    Pending,
    Failed,
    ConfigurationError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestCheckResults {
    pub github: GitHubCheckResults,
    pub withheld_from_github: Vec<String>,
    pub canonical_main_oid: Option<String>,
}

impl RequestCheckResults {
    fn withholds(&self, evaluation: &RequestCheckEvaluation) -> bool {
        evaluation.asks_github() && self.withheld_from_github.contains(&evaluation.request_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckVerdict {
    Passed,
    Pending,
    Failed,
}

pub fn request_checks_outcome(
    request_id: &str,
    head_oid: &str,
    evaluation: Option<&RequestCheckEvaluation>,
    results: &RequestCheckResults,
) -> RequestChecksOutcome {
    let Some(evaluation) = evaluation.filter(|evaluation| {
        evaluation.request_id == request_id && evaluation.head_oid == head_oid
    }) else {
        return RequestChecksOutcome::NotEvaluated;
    };
    if (evaluation.asks_github() && results.github == GitHubCheckResults::Disconnected)
        || results.withholds(evaluation)
    {
        return RequestChecksOutcome::ConfigurationError;
    }
    match evaluation.state {
        RequestCheckEvaluationState::NoChecks => RequestChecksOutcome::Clear,
        RequestCheckEvaluationState::AwaitingApproval => RequestChecksOutcome::AwaitingApproval,
        RequestCheckEvaluationState::ConfigurationError => RequestChecksOutcome::ConfigurationError,
        RequestCheckEvaluationState::Started
            if !evaluation.check_commit_is_current(results.canonical_main_oid.as_deref()) =>
        {
            RequestChecksOutcome::Pending
        }
        RequestCheckEvaluationState::Started => {
            let mut outcome = RequestChecksOutcome::Clear;
            for check in &evaluation.checks {
                match results.github.verdict(&evaluation.tested_oid, &check.name) {
                    CheckVerdict::Passed => {}
                    CheckVerdict::Pending => outcome = RequestChecksOutcome::Pending,
                    CheckVerdict::Failed => return RequestChecksOutcome::Failed,
                }
            }
            outcome
        }
    }
}

pub fn request_checks_message(
    evaluation: &RequestCheckEvaluation,
    results: &RequestCheckResults,
    push: Option<&GitHubPush>,
    now_unix: u64,
) -> Option<String> {
    if let Some(message) = &evaluation.message {
        return Some(message.clone());
    }
    if evaluation.asks_github() && results.github == GitHubCheckResults::Disconnected {
        return Some(
            "This repository is no longer connected to GitHub, so its CI cannot pass. \
             A maintainer can reconnect it in repository settings."
                .to_string(),
        );
    }
    if results.withholds(evaluation) {
        return Some(PRIVATE_REQUESTS_WITHHELD_MESSAGE.to_string());
    }
    if !evaluation.asks_github() {
        return None;
    }
    let pushed_at = push
        .filter(|push| {
            push.state == GitHubPushState::Succeeded
                && push.target_oid.as_deref() == Some(&evaluation.tested_oid)
        })
        .map(|push| push.updated_at_unix)?;
    (now_unix >= pushed_at.saturating_add(GITHUB_WORKFLOWS_START_WITHIN_SECS)
        && !results.github.any_on(&evaluation.tested_oid))
    .then(|| NO_GITHUB_WORKFLOWS_STARTED.to_string())
}

pub fn request_head_awaits_evaluation(request: &Request, outcome: RequestChecksOutcome) -> bool {
    outcome == RequestChecksOutcome::NotEvaluated
        && request.has_pushed_change()
        && !request.is_terminal()
}

pub fn ensure_approving_reviewed_head(
    request: &Request,
    reviewed_head_oid: &str,
) -> Result<(), DomainError> {
    if request.head_oid() != Some(reviewed_head_oid) {
        return Err(DomainError::conflict(
            "This request has a new revision. Review it before approving its CI.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
