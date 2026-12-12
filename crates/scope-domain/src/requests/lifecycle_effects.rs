use super::{
    GitHubPullRequest, GitHubPullRequestJobState, Request, closes_carrier_pull_request,
    retains_request_branch_for_carrier,
};
use crate::github::connection::GitHubConnection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndedRequestEffect {
    PurgeInvitees,
    DeleteGitHubBranch,
    CloseCarrierPullRequest,
    LookupCarrierPullRequest,
    RecomputeChildCarrierBases,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishedMergeEffect {
    DeleteGitHubBranch,
    AwaitCarrierMerge,
    AwaitCarrierLookup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletedDraftEffect {
    DeleteGitHubBranch,
    TombstoneAttachments,
    DeleteRequestRows,
}

pub const DELETED_DRAFT_EFFECTS: [DeletedDraftEffect; 3] = [
    DeletedDraftEffect::DeleteGitHubBranch,
    DeletedDraftEffect::TombstoneAttachments,
    DeletedDraftEffect::DeleteRequestRows,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscardedChangeEffect {
    DeleteGitHubBranch,
    PurgeInvitees,
    DeleteChangeRows,
}

pub const DISCARDED_CHANGE_EFFECTS: [DiscardedChangeEffect; 3] = [
    DiscardedChangeEffect::DeleteGitHubBranch,
    DiscardedChangeEffect::PurgeInvitees,
    DiscardedChangeEffect::DeleteChangeRows,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReopenedRequestEffect {
    ReevaluateChecks,
    MoveOntoMainAfterLandedParent,
    RefreshChildStacks,
    QueueCarrierForDeliveredHead,
}

pub const REOPENED_REQUEST_EFFECTS: [ReopenedRequestEffect; 4] = [
    ReopenedRequestEffect::ReevaluateChecks,
    ReopenedRequestEffect::MoveOntoMainAfterLandedParent,
    ReopenedRequestEffect::RefreshChildStacks,
    ReopenedRequestEffect::QueueCarrierForDeliveredHead,
];

#[derive(Clone, Copy, Debug)]
pub struct RequestCarrierFacts<'a> {
    pub connection: Option<&'a GitHubConnection>,
    pub pull_request: Option<&'a GitHubPullRequest>,
}

pub fn ended_request_effects(
    request: &Request,
    carrier: RequestCarrierFacts<'_>,
) -> Vec<EndedRequestEffect> {
    if !request.is_terminal() {
        return Vec::new();
    }
    let mut effects = vec![EndedRequestEffect::PurgeInvitees];
    if request.change.is_none() {
        return effects;
    }
    if carrier
        .pull_request
        .is_some_and(|pull_request| pull_request.needs_merge_lookup(request, carrier.connection))
    {
        effects.push(EndedRequestEffect::LookupCarrierPullRequest);
    } else if !retains_request_branch_for_carrier(request, carrier.connection, carrier.pull_request)
    {
        effects.push(EndedRequestEffect::DeleteGitHubBranch);
    }
    if closes_carrier_pull_request(request, carrier.connection) {
        effects.push(EndedRequestEffect::CloseCarrierPullRequest);
    }
    effects.push(EndedRequestEffect::RecomputeChildCarrierBases);
    effects
}

pub fn published_merge_effect(
    request: &Request,
    carrier: RequestCarrierFacts<'_>,
) -> PublishedMergeEffect {
    let Some(pull_request) = carrier
        .pull_request
        .filter(|pull_request| pull_request.awaits_github_merge(request, carrier.connection))
    else {
        return PublishedMergeEffect::DeleteGitHubBranch;
    };
    if pull_request.pull_request.is_none()
        && matches!(
            pull_request.job_state,
            GitHubPullRequestJobState::Queued | GitHubPullRequestJobState::Running
        )
    {
        PublishedMergeEffect::AwaitCarrierLookup
    } else {
        PublishedMergeEffect::AwaitCarrierMerge
    }
}
