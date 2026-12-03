use super::{
    Request, RequestActor, RequestCheckEvaluation, RequestEvent, RequestEventKind,
    RequestEventPayload, RequestRevision, RequestState, RequestViewer, advance_request_activity,
    request_policy, validate_required,
};
use crate::error::DomainError;
use crate::requests::validate_git_oid;
use crate::views::Views;
use serde::{Deserialize, Serialize};

mod check_failures;
pub use check_failures::stop_request_auto_merge_for_check_evaluation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestAutoMergeIntentStatus {
    Active,
    Cancelled,
    Stopped,
    Fulfilled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestAutoMergeStopReason {
    RequestChanged,
    RequestClosed,
    AccessRevoked,
    ChecksFailed,
    ChecksConfigurationError,
    MergeConflict,
    RequestBranchMissing,
    ParentRewritten,
    ParentClosed,
    AncestorBlocked,
    NeedsMainUpdate,
}

impl RequestAutoMergeStopReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::RequestChanged => "The request changed after auto-merge was enabled",
            Self::RequestClosed => "The request was closed",
            Self::AccessRevoked => "The authorizing maintainer no longer has access",
            Self::ChecksFailed => "A required result failed or did not finish successfully",
            Self::ChecksConfigurationError => "The request CI could not be configured",
            Self::MergeConflict => "The request no longer merges cleanly with main",
            Self::RequestBranchMissing => "The request branch is unavailable",
            Self::ParentRewritten => "The parent no longer contains the pinned revision",
            Self::ParentClosed => "The parent request was closed",
            Self::AncestorBlocked => "An ancestor request is blocked",
            Self::NeedsMainUpdate => "The request must contain the latest view main",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestAutoMergeIntent {
    pub id: String,
    pub repo_id: String,
    pub repository_incarnation_id: String,
    pub request_id: String,
    pub revision_id: String,
    pub head_oid: String,
    pub actor_user_id: String,
    pub status: RequestAutoMergeIntentStatus,
    pub reason: Option<RequestAutoMergeStopReason>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

impl RequestAutoMergeIntent {
    pub fn is_active(&self) -> bool {
        self.status == RequestAutoMergeIntentStatus::Active
    }

    pub fn validate_facts(&self) -> Result<(), DomainError> {
        for (label, value) in [
            ("auto-merge intent id", self.id.as_str()),
            ("repository id", self.repo_id.as_str()),
            (
                "repository incarnation id",
                self.repository_incarnation_id.as_str(),
            ),
            ("request id", self.request_id.as_str()),
            ("request revision id", self.revision_id.as_str()),
            ("authorizing user id", self.actor_user_id.as_str()),
        ] {
            validate_required(label, value)?;
        }
        validate_git_oid("auto-merge head oid", &self.head_oid)?;
        if self.updated_at_unix < self.created_at_unix {
            return Err(DomainError::conflict(
                "auto-merge update time cannot precede creation time",
            ));
        }
        match (self.status, self.reason) {
            (RequestAutoMergeIntentStatus::Stopped, Some(_)) => Ok(()),
            (RequestAutoMergeIntentStatus::Stopped, None) => Err(DomainError::conflict(
                "stopped auto-merge intent requires a reason",
            )),
            (_, Some(_)) => Err(DomainError::conflict(
                "only a stopped auto-merge intent can have a reason",
            )),
            (_, None) => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestAutoMergeWaitingReason {
    CheckEvaluationMissing,
    ChecksAwaitingApproval,
    ChecksPending,
    ReviewsPending,
    ReviewFindingsOpen,
    WaitingForParent,
}

impl RequestAutoMergeWaitingReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::CheckEvaluationMissing => "Waiting for CI evaluation",
            Self::ChecksAwaitingApproval => "Waiting for CI approval",
            Self::ChecksPending => "Waiting for CI to finish",
            Self::ReviewsPending => "Waiting for required review bots to finish",
            Self::ReviewFindingsOpen => "Waiting for review bot discussions to be resolved",
            Self::WaitingForParent => "Waiting for the parent request to land",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestAutoMergeReadiness {
    Ready,
    Waiting(RequestAutoMergeWaitingReason),
    Stop(RequestAutoMergeStopReason),
}

impl RequestAutoMergeReadiness {
    pub const fn waiting_reason(self) -> Option<RequestAutoMergeWaitingReason> {
        match self {
            Self::Waiting(reason) => Some(reason),
            Self::Ready | Self::Stop(_) => None,
        }
    }

    pub const fn waiting_reason_message(self) -> Option<&'static str> {
        match self.waiting_reason() {
            Some(reason) => Some(reason.message()),
            None => None,
        }
    }
}

pub fn request_auto_merge_readiness(gate: super::MergeGateDecision) -> RequestAutoMergeReadiness {
    use super::RequestMergeabilityStatus;
    let Some(decision) = gate.request_mergeability() else {
        return RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::AccessRevoked);
    };
    match decision.status {
        RequestMergeabilityStatus::Ready => RequestAutoMergeReadiness::Ready,
        RequestMergeabilityStatus::ChecksNotEvaluated => RequestAutoMergeReadiness::Waiting(
            RequestAutoMergeWaitingReason::CheckEvaluationMissing,
        ),
        RequestMergeabilityStatus::ChecksAwaitingApproval => RequestAutoMergeReadiness::Waiting(
            RequestAutoMergeWaitingReason::ChecksAwaitingApproval,
        ),
        RequestMergeabilityStatus::ChecksPending
        | RequestMergeabilityStatus::RepositoryNotReady => {
            RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::ChecksPending)
        }
        RequestMergeabilityStatus::ReviewsPending => {
            RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::ReviewsPending)
        }
        RequestMergeabilityStatus::ReviewFindingsOpen => {
            RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::ReviewFindingsOpen)
        }
        RequestMergeabilityStatus::ChecksFailed => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksFailed)
        }
        RequestMergeabilityStatus::ChecksConfigurationError => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksConfigurationError)
        }
        RequestMergeabilityStatus::NotMaintainer => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::AccessRevoked)
        }
        RequestMergeabilityStatus::Closed => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::RequestClosed)
        }
        RequestMergeabilityStatus::MissingRequestBranch => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::RequestBranchMissing)
        }
        RequestMergeabilityStatus::WaitingForParent => {
            RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::WaitingForParent)
        }
        RequestMergeabilityStatus::ParentRewritten => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ParentRewritten)
        }
        RequestMergeabilityStatus::ParentClosed => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ParentClosed)
        }
        RequestMergeabilityStatus::AncestorBlocked => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::AncestorBlocked)
        }
        RequestMergeabilityStatus::NeedsMainUpdate => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::NeedsMainUpdate)
        }
        RequestMergeabilityStatus::IntegrationConflict => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::MergeConflict)
        }
        RequestMergeabilityStatus::NoChangeYet
        | RequestMergeabilityStatus::Draft
        | RequestMergeabilityStatus::Merged => {
            RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::RequestChanged)
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuthorizeRequestAutoMergeInput {
    pub id: String,
    pub repo_id: String,
    pub repository_incarnation_id: String,
    pub request_id: String,
    pub actor_user_id: String,
    pub readiness: RequestAutoMergeReadiness,
    pub expected_revision_id: String,
    pub expected_head_oid: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct CancelRequestAutoMergeInput {
    pub request_id: String,
    pub actor_user_id: String,
    pub actor_is_maintainer: bool,
    pub expected_intent_id: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestAutoMergeMutation {
    pub request: Request,
    pub intent: RequestAutoMergeIntent,
    pub event: RequestEvent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoppedAutoMergeIntent {
    pub repository_incarnation_id: String,
    pub request_id: String,
    pub reason: RequestAutoMergeStopReason,
}

impl RequestAutoMergeMutation {
    pub fn stopped(&self) -> Option<StoppedAutoMergeIntent> {
        Some(StoppedAutoMergeIntent {
            repository_incarnation_id: self.intent.repository_incarnation_id.clone(),
            request_id: self.intent.request_id.clone(),
            reason: self.intent.reason?,
        })
    }
}

pub fn request_auto_merge_can_enable(
    request: &Request,
    revision: Option<&RequestRevision>,
    current_intent: Option<&RequestAutoMergeIntent>,
    readiness: RequestAutoMergeReadiness,
    viewer: RequestViewer<'_>,
    views: &Views,
) -> bool {
    readiness.waiting_reason().is_some()
        && request_auto_merge_eligibility(
            request,
            revision,
            current_intent,
            request_policy(request, viewer, views).permissions.can_merge,
            readiness,
        )
        .is_ok()
}

pub fn request_auto_merge_can_cancel(
    request: &Request,
    current_intent: Option<&RequestAutoMergeIntent>,
    actor_is_maintainer: bool,
) -> bool {
    actor_is_maintainer
        && request.state() == RequestState::Open
        && current_intent.is_some_and(|intent| {
            intent.request_id == request.id
                && request.head_oid() == Some(intent.head_oid.as_str())
                && intent.is_active()
        })
}

pub fn authorize_request_auto_merge(
    request: &Request,
    actor: RequestActor<'_>,
    revision: &RequestRevision,
    current_intent: Option<&RequestAutoMergeIntent>,
    input: AuthorizeRequestAutoMergeInput,
) -> Result<RequestAutoMergeMutation, DomainError> {
    validate_required("auto-merge intent id", &input.id)?;
    validate_required("repository id", &input.repo_id)?;
    validate_required(
        "repository incarnation id",
        &input.repository_incarnation_id,
    )?;
    validate_required("request id", &input.request_id)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("expected request revision id", &input.expected_revision_id)?;
    validate_git_oid("expected auto-merge head oid", &input.expected_head_oid)?;
    validate_required("auto-merge event id", &input.event_id)?;
    if request.id != input.request_id {
        return Err(DomainError::not_found("request not found"));
    }
    if request.repo_id != input.repo_id {
        return Err(DomainError::conflict(
            "auto-merge repository does not match the request",
        ));
    }
    if input.now_unix < revision.created_at_unix {
        return Err(DomainError::invalid_input(
            "auto-merge authorization cannot predate the request revision",
        ));
    }
    request_auto_merge_eligibility(
        request,
        Some(revision),
        current_intent,
        actor.permissions(request, &input.actor_user_id).can_merge,
        input.readiness,
    )?;
    let head_oid = request.change()?.head_oid.clone();
    if revision.id != input.expected_revision_id || head_oid != input.expected_head_oid {
        return Err(DomainError::conflict(
            "request revision changed before auto-merge was enabled",
        ));
    }

    let intent = RequestAutoMergeIntent {
        id: input.id,
        repo_id: input.repo_id,
        repository_incarnation_id: input.repository_incarnation_id,
        request_id: request.id.clone(),
        revision_id: revision.id.clone(),
        head_oid,
        actor_user_id: input.actor_user_id.clone(),
        status: RequestAutoMergeIntentStatus::Active,
        reason: None,
        created_at_unix: input.now_unix,
        updated_at_unix: input.now_unix,
    };
    intent.validate_facts()?;
    transition(
        request,
        &intent,
        input.actor_user_id,
        input.event_id,
        input.now_unix,
        RequestEventPayload::AutoMergeEnabled {
            intent_id: intent.id.clone(),
            revision_id: intent.revision_id.clone(),
            head_oid: intent.head_oid.clone(),
        },
    )
}

pub fn cancel_request_auto_merge(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    input: CancelRequestAutoMergeInput,
) -> Result<RequestAutoMergeMutation, DomainError> {
    validate_transition_input(
        request,
        intent,
        &input.request_id,
        &input.expected_intent_id,
        &input.event_id,
        input.now_unix,
    )?;
    validate_required("actor user id", &input.actor_user_id)?;
    if !input.actor_is_maintainer {
        return Err(DomainError::forbidden("repo maintainer required"));
    }
    if request.state() != RequestState::Open {
        return Err(DomainError::conflict(
            "auto-merge cannot be cancelled after the request became terminal",
        ));
    }
    transition(
        request,
        intent,
        input.actor_user_id,
        input.event_id,
        input.now_unix,
        RequestEventPayload::AutoMergeCancelled {
            intent_id: intent.id.clone(),
            revision_id: intent.revision_id.clone(),
            head_oid: intent.head_oid.clone(),
        },
    )
}

pub fn request_auto_merge_event_id(kind: &str, intent_id: &str) -> String {
    format!("request_auto_merge_{kind}_{intent_id}")
}

pub fn stop_request_auto_merge(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    reason: RequestAutoMergeStopReason,
    event_id: String,
    now_unix: u64,
) -> Result<RequestAutoMergeMutation, DomainError> {
    validate_active_transition(request, intent, &event_id, now_unix)?;
    transition(
        request,
        intent,
        intent.actor_user_id.clone(),
        event_id,
        now_unix,
        RequestEventPayload::AutoMergeStopped {
            intent_id: intent.id.clone(),
            revision_id: intent.revision_id.clone(),
            head_oid: intent.head_oid.clone(),
            reason,
        },
    )
}

pub fn fulfill_request_auto_merge(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    main_oid: String,
    event_id: String,
    now_unix: u64,
) -> Result<RequestAutoMergeMutation, DomainError> {
    validate_active_transition(request, intent, &event_id, now_unix)?;
    validate_required("merged main oid", &main_oid)?;
    if request.state() != RequestState::Merged
        || request.lifecycle.merged_head_oid.as_deref() != Some(intent.head_oid.as_str())
        || request.lifecycle.merged_main_oid.as_deref() != Some(main_oid.as_str())
    {
        return Err(DomainError::conflict(
            "auto-merge can only be fulfilled by its committed request merge",
        ));
    }
    transition(
        request,
        intent,
        intent.actor_user_id.clone(),
        event_id,
        now_unix,
        RequestEventPayload::AutoMergeFulfilled {
            intent_id: intent.id.clone(),
            revision_id: intent.revision_id.clone(),
            head_oid: intent.head_oid.clone(),
            main_oid,
        },
    )
}

fn request_auto_merge_eligibility(
    request: &Request,
    revision: Option<&RequestRevision>,
    current_intent: Option<&RequestAutoMergeIntent>,
    actor_can_merge: bool,
    readiness: RequestAutoMergeReadiness,
) -> Result<(), DomainError> {
    if !actor_can_merge {
        return Err(DomainError::forbidden(
            "auto-merge needs someone who may merge this request",
        ));
    }
    let change = request.change()?;
    if matches!(change.base, super::RequestBase::Request { .. })
        && !matches!(
            change.stack_status,
            super::RequestStackStatus::WaitingForParent | super::RequestStackStatus::ParentExtended
        )
    {
        return Err(DomainError::conflict(
            change
                .stack_status
                .auto_merge_stop_reason()
                .unwrap_or(RequestAutoMergeStopReason::RequestChanged)
                .message(),
        ));
    }
    if let RequestAutoMergeReadiness::Stop(reason) = readiness {
        return Err(DomainError::conflict(reason.message()));
    }
    if request.state() != RequestState::Open {
        return Err(DomainError::conflict(
            "auto-merge can only be enabled for an open request",
        ));
    }
    if !change.is_pushed() {
        return Err(DomainError::conflict("request branch is unavailable"));
    }
    let Some(revision) = revision else {
        return Err(DomainError::conflict(
            "request revision is required to enable auto-merge",
        ));
    };
    if revision.request_id != request.id || revision.new_head_oid != change.head_oid {
        return Err(DomainError::conflict(
            "request revision does not match the current head",
        ));
    }
    if current_intent.is_some_and(RequestAutoMergeIntent::is_active) {
        return Err(DomainError::conflict("auto-merge is already enabled"));
    }
    Ok(())
}

fn validate_transition_input(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    request_id: &str,
    expected_intent_id: &str,
    event_id: &str,
    now_unix: u64,
) -> Result<(), DomainError> {
    validate_required("request id", request_id)?;
    validate_required("expected auto-merge intent id", expected_intent_id)?;
    if request.id != request_id || intent.request_id != request_id {
        return Err(DomainError::not_found(
            "request auto-merge intent not found",
        ));
    }
    if intent.id != expected_intent_id {
        return Err(DomainError::conflict("auto-merge authorization changed"));
    }
    validate_active_transition(request, intent, event_id, now_unix)
}

fn validate_active_transition(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    event_id: &str,
    now_unix: u64,
) -> Result<(), DomainError> {
    validate_required("auto-merge event id", event_id)?;
    if intent.request_id != request.id {
        return Err(DomainError::not_found(
            "request auto-merge intent not found",
        ));
    }
    if !intent.is_active() {
        return Err(DomainError::conflict("auto-merge is no longer active"));
    }
    if now_unix < intent.updated_at_unix {
        return Err(DomainError::invalid_input(
            "auto-merge transition cannot predate the intent",
        ));
    }
    Ok(())
}

fn transition(
    request: &Request,
    intent: &RequestAutoMergeIntent,
    event_actor_user_id: String,
    event_id: String,
    now_unix: u64,
    payload: RequestEventPayload,
) -> Result<RequestAutoMergeMutation, DomainError> {
    let mut intent = intent.clone();
    let (status, reason, kind) = match &payload {
        RequestEventPayload::AutoMergeEnabled { .. } => (
            RequestAutoMergeIntentStatus::Active,
            None,
            RequestEventKind::AutoMergeEnabled,
        ),
        RequestEventPayload::AutoMergeCancelled { .. } => (
            RequestAutoMergeIntentStatus::Cancelled,
            None,
            RequestEventKind::AutoMergeCancelled,
        ),
        RequestEventPayload::AutoMergeStopped { reason, .. } => (
            RequestAutoMergeIntentStatus::Stopped,
            Some(*reason),
            RequestEventKind::AutoMergeStopped,
        ),
        RequestEventPayload::AutoMergeFulfilled { .. } => (
            RequestAutoMergeIntentStatus::Fulfilled,
            None,
            RequestEventKind::AutoMergeFulfilled,
        ),
        RequestEventPayload::Started { .. }
        | RequestEventPayload::Submitted { .. }
        | RequestEventPayload::RevisionPushed { .. }
        | RequestEventPayload::BaseRetargeted { .. }
        | RequestEventPayload::Merged { .. }
        | RequestEventPayload::Closed { .. }
        | RequestEventPayload::Reopened { .. }
        | RequestEventPayload::IdentityEdited { .. }
        | RequestEventPayload::WorkStarted {}
        | RequestEventPayload::WorkReleased {}
        | RequestEventPayload::ChangeAttached { .. }
        | RequestEventPayload::DiscussionResolved { .. }
        | RequestEventPayload::DiscussionReopened { .. } => {
            unreachable!("auto-merge transition creates only auto-merge events")
        }
    };
    intent.status = status;
    intent.reason = reason;
    intent.updated_at_unix = now_unix;
    intent.validate_facts()?;

    let mut request = request.clone();
    request.updated_at_unix = request.updated_at_unix.max(now_unix);
    let position = advance_request_activity(&mut request)?;
    let event = RequestEvent {
        id: event_id,
        request_id: request.id.clone(),
        actor_user_id: Some(event_actor_user_id),
        kind,
        position,
        payload,
        created_at_unix: now_unix,
    };
    request.validate_facts()?;
    Ok(RequestAutoMergeMutation {
        request,
        intent,
        event,
    })
}

#[cfg(test)]
mod tests;
