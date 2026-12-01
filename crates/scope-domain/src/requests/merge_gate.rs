pub const GITHUB_CHECK_MERGE_FRESHNESS_SECS: u64 = 60;

use super::access::request_merger;
use super::{Request, RequestChecksOutcome, RequestReviewsOutcome, RequestState, RequestViewer};
use crate::error::DomainError;
use crate::repository::{
    RepoLifecycleState,
    access::{MainPushMode, RepositoryAccess},
};
use crate::views::{ViewId, Views};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestMergeabilityStatus {
    Ready,
    RepositoryNotReady,
    NoChangeYet,
    Draft,
    Closed,
    Merged,
    NotMaintainer,
    MissingRequestBranch,
    ChecksNotEvaluated,
    ChecksAwaitingApproval,
    ChecksPending,
    ChecksFailed,
    ChecksConfigurationError,
    ReviewsPending,
    ReviewFindingsOpen,
    WaitingForParent,
    ParentRewritten,
    ParentClosed,
    AncestorBlocked,
    IntegrationConflict,
    NeedsMainUpdate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestMergeability {
    pub status: RequestMergeabilityStatus,
    pub reason: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeGateAuthority {
    RequestMerge,
    AuthorizedMainPush,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MainAdvanceKind {
    Push,
    NativeMerge,
}

impl MainAdvanceKind {
    pub fn landing_gate(
        self,
        repository_lifecycle: RepoLifecycleState,
        request: &Request,
        viewer: &RequestViewer<'_>,
        views: &Views,
    ) -> MergeGateDecision {
        match self {
            Self::Push => evaluate_merge_gate(MergeGateInput::AuthorizedMainPush {
                repository_lifecycle,
                access: &viewer.access,
                views,
            }),
            Self::NativeMerge => MergeGateDecision::RequestMerge(request_merge_authorization(
                repository_lifecycle,
                request.author_user_id.as_deref(),
                &request.view,
                viewer,
                views,
            )),
        }
    }
}

pub enum MergeGateInput<'a> {
    RequestMerge {
        repository_lifecycle: RepoLifecycleState,
        subject: RequestMergeSubject<'a>,
        viewer: &'a RequestViewer<'a>,
        views: &'a Views,
        checks: RequestChecksOutcome,
        reviews: RequestReviewsOutcome,
    },
    AuthorizedMainPush {
        repository_lifecycle: RepoLifecycleState,
        access: &'a RepositoryAccess,
        views: &'a Views,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeGateDecision {
    RequestMerge(RequestMergeability),
    AuthorizedMainPush,
    MainPushDenied,
}

impl MergeGateDecision {
    pub fn authority(self) -> Option<MergeGateAuthority> {
        match self {
            Self::RequestMerge(decision) if decision.status == RequestMergeabilityStatus::Ready => {
                Some(MergeGateAuthority::RequestMerge)
            }
            Self::AuthorizedMainPush => Some(MergeGateAuthority::AuthorizedMainPush),
            Self::RequestMerge(_) | Self::MainPushDenied => None,
        }
    }

    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Self::RequestMerge(decision)
                if decision.status == RequestMergeabilityStatus::NeedsMainUpdate =>
            {
                super::RequestStackStatus::NeedsMainUpdate.merge_refusal()
            }
            Self::RequestMerge(decision) => decision.reason,
            Self::AuthorizedMainPush => None,
            Self::MainPushDenied => Some("full-view main push access required"),
        }
    }

    pub fn request_mergeability(self) -> Option<RequestMergeability> {
        match self {
            Self::RequestMerge(decision) => Some(decision),
            Self::AuthorizedMainPush | Self::MainPushDenied => None,
        }
    }
}

pub fn evaluate_merge_gate(input: MergeGateInput<'_>) -> MergeGateDecision {
    match input {
        MergeGateInput::RequestMerge {
            repository_lifecycle,
            subject,
            viewer,
            views,
            checks,
            reviews,
        } => MergeGateDecision::RequestMerge(evaluate_request_merge(
            repository_lifecycle,
            subject,
            viewer,
            views,
            checks,
            reviews,
        )),
        MergeGateInput::AuthorizedMainPush {
            repository_lifecycle,
            access,
            views,
        } => match access.main_push_mode(repository_lifecycle, views) {
            MainPushMode::FirstPush | MainPushMode::Ready => MergeGateDecision::AuthorizedMainPush,
            MainPushMode::Denied | MainPushMode::ThroughView(_) => {
                MergeGateDecision::MainPushDenied
            }
        },
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RequestMergeSubject<'a> {
    pub author_user_id: Option<&'a str>,
    pub view: &'a ViewId,
    pub state: RequestState,
    pub has_pushed_head: bool,
    pub awaits_change: bool,
    pub stack_status: Option<super::RequestStackStatus>,
}

impl<'a> RequestMergeSubject<'a> {
    pub fn new(request: &'a Request, view_mains: &super::RequestViewMains) -> Self {
        Self {
            author_user_id: request.author_user_id.as_deref(),
            view: &request.view,
            state: request.state(),
            has_pushed_head: request.has_pushed_change(),
            awaits_change: request.awaits_change(),
            stack_status: request.stack_status_at(view_mains),
        }
    }
}

pub(super) fn evaluate_request_merge(
    repository_lifecycle: RepoLifecycleState,
    subject: RequestMergeSubject<'_>,
    viewer: &RequestViewer<'_>,
    views: &Views,
    checks: RequestChecksOutcome,
    reviews: RequestReviewsOutcome,
) -> RequestMergeability {
    let readiness = evaluate_request_readiness(repository_lifecycle, subject, checks, reviews);
    if subject.state != RequestState::Open
        || matches!(
            readiness.status,
            RequestMergeabilityStatus::RepositoryNotReady
                | RequestMergeabilityStatus::NeedsMainUpdate
        )
    {
        return readiness;
    }
    let authorization = request_merge_authorization(
        repository_lifecycle,
        subject.author_user_id,
        subject.view,
        viewer,
        views,
    );
    if authorization.status != RequestMergeabilityStatus::Ready {
        return authorization;
    }
    readiness
}

fn request_merge_authorization(
    repository_lifecycle: RepoLifecycleState,
    author_user_id: Option<&str>,
    request_view: &ViewId,
    viewer: &RequestViewer<'_>,
    views: &Views,
) -> RequestMergeability {
    if repository_lifecycle != RepoLifecycleState::Ready {
        return repository_not_ready();
    }
    if !viewer.access.is_maintainer() {
        return RequestMergeability {
            status: RequestMergeabilityStatus::NotMaintainer,
            reason: Some("repo maintainer required"),
        };
    }
    if !request_merger(viewer, author_user_id, request_view, views) {
        return RequestMergeability {
            status: RequestMergeabilityStatus::NotMaintainer,
            reason: Some("merging needs a maintainer who reads the full view"),
        };
    }
    RequestMergeability {
        status: RequestMergeabilityStatus::Ready,
        reason: None,
    }
}

fn repository_not_ready() -> RequestMergeability {
    RequestMergeability {
        status: RequestMergeabilityStatus::RepositoryNotReady,
        reason: Some("repo must be ready before merge"),
    }
}

pub(super) fn evaluate_request_readiness(
    repository_lifecycle: RepoLifecycleState,
    subject: RequestMergeSubject<'_>,
    checks: RequestChecksOutcome,
    reviews: RequestReviewsOutcome,
) -> RequestMergeability {
    if repository_lifecycle != RepoLifecycleState::Ready {
        return repository_not_ready();
    }
    let (status, reason) = match subject.state {
        RequestState::Closed => (RequestMergeabilityStatus::Closed, Some("request is closed")),
        RequestState::Merged => (RequestMergeabilityStatus::Merged, Some("request is merged")),
        RequestState::Asked | RequestState::Draft if subject.awaits_change => (
            RequestMergeabilityStatus::NoChangeYet,
            Some("request has no change yet"),
        ),
        RequestState::Asked | RequestState::Draft => (
            RequestMergeabilityStatus::Draft,
            Some("request is not submitted"),
        ),
        RequestState::Open if !subject.has_pushed_head => (
            RequestMergeabilityStatus::MissingRequestBranch,
            Some("request branch has not been pushed"),
        ),
        RequestState::Open
            if let Some(stack_status) = subject.stack_status
                && let Some(stack_mergeability) = request_stack_mergeability(stack_status)
                && (stack_status.requires_restack()
                    || (!matches!(
                        checks,
                        RequestChecksOutcome::Failed | RequestChecksOutcome::ConfigurationError
                    ) && reviews != RequestReviewsOutcome::FindingsOpen)) =>
        {
            return stack_mergeability;
        }
        RequestState::Open => match (checks, reviews) {
            (RequestChecksOutcome::Failed, _) => (
                RequestMergeabilityStatus::ChecksFailed,
                Some("a required result did not succeed"),
            ),
            (RequestChecksOutcome::ConfigurationError, _) => (
                RequestMergeabilityStatus::ChecksConfigurationError,
                Some("the request head's CI cannot run as configured"),
            ),
            (_, RequestReviewsOutcome::FindingsOpen) => (
                RequestMergeabilityStatus::ReviewFindingsOpen,
                Some("a review bot's discussion is unresolved"),
            ),
            (RequestChecksOutcome::NotEvaluated, _) => (
                RequestMergeabilityStatus::ChecksNotEvaluated,
                Some("CI has not been evaluated for this commit yet"),
            ),
            (RequestChecksOutcome::AwaitingApproval, _) => (
                RequestMergeabilityStatus::ChecksAwaitingApproval,
                Some("CI is waiting for a maintainer to start it"),
            ),
            (RequestChecksOutcome::Pending, _) => (
                RequestMergeabilityStatus::ChecksPending,
                Some("CI has not finished"),
            ),
            (RequestChecksOutcome::Clear, RequestReviewsOutcome::Pending) => (
                RequestMergeabilityStatus::ReviewsPending,
                Some("a required review bot has not finished the latest commit"),
            ),
            (RequestChecksOutcome::Clear, RequestReviewsOutcome::Clear) => {
                (RequestMergeabilityStatus::Ready, None)
            }
        },
    };
    RequestMergeability { status, reason }
}

fn request_stack_mergeability(status: super::RequestStackStatus) -> Option<RequestMergeability> {
    let mergeability = match status {
        super::RequestStackStatus::Main => return None,
        super::RequestStackStatus::WaitingForParent | super::RequestStackStatus::ParentExtended => {
            RequestMergeabilityStatus::WaitingForParent
        }
        super::RequestStackStatus::ParentRewritten => RequestMergeabilityStatus::ParentRewritten,
        super::RequestStackStatus::ParentClosed => RequestMergeabilityStatus::ParentClosed,
        super::RequestStackStatus::AncestorBlocked => RequestMergeabilityStatus::AncestorBlocked,
        super::RequestStackStatus::NeedsMainUpdate => RequestMergeabilityStatus::NeedsMainUpdate,
        super::RequestStackStatus::IntegrationConflict => {
            RequestMergeabilityStatus::IntegrationConflict
        }
    };
    Some(RequestMergeability {
        status: mergeability,
        reason: status.blocking_reason(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestMainPushCompletion {
    Complete,
    DeferUntilParentLands,
}

pub fn request_main_push_completion(
    request: &Request,
    landing: super::MergeRequestLanding<'_>,
) -> Result<RequestMainPushCompletion, DomainError> {
    validate_main_landing(request, landing)?;
    if matches!(request.change()?.base, super::RequestBase::Request { .. }) {
        return Ok(RequestMainPushCompletion::DeferUntilParentLands);
    }
    validate_request_merge_execution(request, landing)?;
    Ok(RequestMainPushCompletion::Complete)
}

fn validate_main_landing(
    request: &Request,
    landing: super::MergeRequestLanding<'_>,
) -> Result<(), DomainError> {
    match landing {
        super::MergeRequestLanding::ContainingMain {
            contains_request_head: false,
        } => Err(DomainError::conflict(
            "containing main must contain the request head",
        )),
        super::MergeRequestLanding::GitHubMerge(merge) if !merge.lands(request) => {
            Err(DomainError::conflict(
                "main must contain the merge commit of the request's pull request",
            ))
        }
        super::MergeRequestLanding::NativeMerge
        | super::MergeRequestLanding::ContainingMain { .. }
        | super::MergeRequestLanding::GitHubMerge(_) => Ok(()),
    }
}

pub(super) fn validate_request_merge_execution(
    request: &Request,
    landing: super::MergeRequestLanding<'_>,
) -> Result<(), DomainError> {
    let change = request.change()?;
    if landing != super::MergeRequestLanding::NativeMerge {
        validate_main_landing(request, landing)?;
        if !matches!(change.base, super::RequestBase::Main { .. }) {
            return Err(DomainError::conflict("parent request must land first"));
        }
        if matches!(
            change.stack_status,
            super::RequestStackStatus::IntegrationConflict
                | super::RequestStackStatus::NeedsMainUpdate
        ) {
            return Ok(());
        }
    }
    if let Some(refusal) = change.stack_status.merge_refusal() {
        return Err(DomainError::conflict(refusal));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
