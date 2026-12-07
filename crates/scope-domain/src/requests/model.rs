use crate::error::DomainError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestActorRole {
    Public,
    Member,
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestState {
    Asked,
    Draft,
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestChange {
    pub branch_name: String,
    pub base: super::RequestBase,
    pub base_version: u64,
    pub stack_status: super::RequestStackStatus,
    pub stack_depth: u32,
    pub main_ancestor_oid: String,
    pub head_oid: String,
    pub pushed_at_unix: Option<u64>,
}

impl RequestChange {
    pub fn on_main(branch_name: String, main_oid: &str) -> Self {
        Self {
            branch_name,
            base: super::RequestBase::Main {
                review_base_oid: main_oid.to_string(),
            },
            base_version: 1,
            stack_status: super::RequestStackStatus::Main,
            stack_depth: 1,
            main_ancestor_oid: main_oid.to_string(),
            head_oid: main_oid.to_string(),
            pushed_at_unix: None,
        }
    }

    pub fn with_placement_hidden(self) -> Self {
        Self {
            pushed_at_unix: self.pushed_at_unix,
            ..Self::on_main(self.branch_name, &self.main_ancestor_oid)
        }
    }

    pub fn is_pushed(&self) -> bool {
        self.pushed_at_unix.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub repo_id: String,
    pub author_user_id: Option<String>,
    pub author_role: RequestActorRole,
    pub view: crate::views::ViewId,
    pub change: Option<RequestChange>,
    pub title: String,
    pub description_markdown: String,
    pub ask: Option<super::RequestAsk>,
    pub activity_version: u64,
    pub(in crate::requests) lifecycle: RequestLifecycle,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRequest {
    pub id: String,
    pub repo_id: String,
    pub author_user_id: Option<String>,
    pub author_role: RequestActorRole,
    pub view: crate::views::ViewId,
    pub change: Option<RequestChange>,
    pub title: String,
    pub description_markdown: String,
    pub ask: Option<super::RequestAsk>,
    pub activity_version: u64,
    pub lifecycle: RequestLifecycle,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestCloseReason {
    Completed,
    NotPlanned,
    Duplicate,
}

impl RequestCloseReason {
    pub fn names_a_request(self) -> bool {
        match self {
            Self::Completed | Self::Duplicate => true,
            Self::NotPlanned => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestLifecycle {
    pub submitted_at_unix: Option<u64>,
    pub closed_at_unix: Option<u64>,
    pub closed_by_user_id: Option<String>,
    pub close_reason: Option<RequestCloseReason>,
    pub close_named_request_id: Option<String>,
    pub merged_at_unix: Option<u64>,
    pub merged_by_user_id: Option<String>,
    pub merged_head_oid: Option<String>,
    pub merged_main_oid: Option<String>,
    pub merged_onto_main_oid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainComparisonBase<'a> {
    CurrentMain,
    LandedOnto(&'a str),
    Unrecorded,
}

impl RequestState {
    pub fn advertised_in_git(self) -> bool {
        matches!(self, Self::Asked | Self::Draft | Self::Open)
    }

    pub fn is_unsubmitted(self) -> bool {
        matches!(self, Self::Asked | Self::Draft)
    }

    pub fn from_timestamps(
        merged_at_unix: Option<u64>,
        closed_at_unix: Option<u64>,
        submitted_at_unix: Option<u64>,
        asked: bool,
    ) -> Self {
        if merged_at_unix.is_some() {
            Self::Merged
        } else if closed_at_unix.is_some() {
            Self::Closed
        } else if submitted_at_unix.is_some() {
            Self::Open
        } else if asked {
            Self::Asked
        } else {
            Self::Draft
        }
    }
}

impl Request {
    pub fn restore(stored: StoredRequest) -> Result<Self, DomainError> {
        let request = Self {
            id: stored.id,
            repo_id: stored.repo_id,
            author_user_id: stored.author_user_id,
            author_role: stored.author_role,
            view: stored.view,
            change: stored.change,
            title: stored.title,
            description_markdown: stored.description_markdown,
            ask: stored.ask,
            activity_version: stored.activity_version,
            lifecycle: stored.lifecycle,
            created_at_unix: stored.created_at_unix,
            updated_at_unix: stored.updated_at_unix,
        };
        request.validate_facts()?;
        Ok(request)
    }

    pub fn stored(&self) -> StoredRequest {
        StoredRequest {
            id: self.id.clone(),
            repo_id: self.repo_id.clone(),
            author_user_id: self.author_user_id.clone(),
            author_role: self.author_role,
            view: self.view.clone(),
            change: self.change.clone(),
            title: self.title.clone(),
            description_markdown: self.description_markdown.clone(),
            ask: self.ask.clone(),
            activity_version: self.activity_version,
            lifecycle: self.lifecycle.clone(),
            created_at_unix: self.created_at_unix,
            updated_at_unix: self.updated_at_unix,
        }
    }

    pub fn lifecycle(&self) -> &RequestLifecycle {
        &self.lifecycle
    }

    pub fn object_author_id(&self) -> &str {
        self.author_user_id.as_deref().unwrap_or(&self.id)
    }

    pub fn change(&self) -> Result<&RequestChange, DomainError> {
        self.change.as_ref().ok_or_else(no_change_yet)
    }

    pub fn change_mut(&mut self) -> Result<&mut RequestChange, DomainError> {
        self.change.as_mut().ok_or_else(no_change_yet)
    }

    pub fn reads_view_main(&self, views: &crate::views::Views) -> bool {
        !self.awaits_change()
            && self
                .change
                .as_ref()
                .is_some_and(|change| change.stack_status.depends_on_view_main(views, &self.view))
    }

    pub fn branch_name(&self) -> Option<&str> {
        self.change
            .as_ref()
            .map(|change| change.branch_name.as_str())
    }

    pub fn head_oid(&self) -> Option<&str> {
        self.change.as_ref().map(|change| change.head_oid.as_str())
    }

    pub fn main_ancestor_oid(&self) -> Option<&str> {
        self.change
            .as_ref()
            .map(|change| change.main_ancestor_oid.as_str())
    }

    pub fn has_pushed_change(&self) -> bool {
        self.change.as_ref().is_some_and(RequestChange::is_pushed)
    }

    pub fn awaits_change(&self) -> bool {
        self.ask.is_some() && !self.has_pushed_change()
    }

    pub fn handle(&self) -> String {
        match (&self.ask, &self.change) {
            (Some(ask), _) => ask.handle(),
            (None, Some(change)) => change.branch_name.clone(),
            (None, None) => self.id.clone(),
        }
    }

    pub fn stack_status_at(
        &self,
        view_mains: &super::RequestViewMains,
    ) -> Option<super::RequestStackStatus> {
        self.change.as_ref().map(|change| {
            view_mains.stack_status(
                &self.view,
                &change.main_ancestor_oid,
                change.stack_status,
                self.awaits_change(),
            )
        })
    }

    pub fn with_change_hidden(mut self) -> Self {
        self.change = self.change.map(RequestChange::with_placement_hidden);
        self
    }

    pub fn state(&self) -> RequestState {
        RequestState::from_timestamps(
            self.lifecycle.merged_at_unix,
            self.lifecycle.closed_at_unix,
            self.lifecycle.submitted_at_unix,
            self.ask.is_some(),
        )
    }

    pub fn submitted_at_unix(&self) -> Option<u64> {
        self.lifecycle.submitted_at_unix
    }

    pub fn closed_at_unix(&self) -> Option<u64> {
        self.lifecycle.closed_at_unix
    }

    pub fn closed_by_user_id(&self) -> Option<&str> {
        self.lifecycle.closed_by_user_id.as_deref()
    }

    pub fn close_reason(&self) -> Option<RequestCloseReason> {
        self.lifecycle.close_reason
    }

    pub fn close_named_request_id(&self) -> Option<&str> {
        self.lifecycle.close_named_request_id.as_deref()
    }

    pub fn merged_at_unix(&self) -> Option<u64> {
        self.lifecycle.merged_at_unix
    }

    pub fn merged_by_user_id(&self) -> Option<&str> {
        self.lifecycle.merged_by_user_id.as_deref()
    }

    pub fn merged_head_oid(&self) -> Option<&str> {
        self.lifecycle.merged_head_oid.as_deref()
    }

    pub fn merged_main_oid(&self) -> Option<&str> {
        self.lifecycle.merged_main_oid.as_deref()
    }

    pub fn merged_onto_main_oid(&self) -> Option<&str> {
        self.lifecycle.merged_onto_main_oid.as_deref()
    }

    pub fn main_comparison_base(&self) -> MainComparisonBase<'_> {
        match (self.merged_main_oid(), self.merged_onto_main_oid()) {
            (None, _) => MainComparisonBase::CurrentMain,
            (Some(_), Some(onto)) => MainComparisonBase::LandedOnto(onto),
            (Some(_), None) => MainComparisonBase::Unrecorded,
        }
    }

    pub fn is_author(&self, user_id: &str) -> bool {
        self.author_user_id.as_deref() == Some(user_id)
    }

    pub fn is_submitted(&self) -> bool {
        self.lifecycle.submitted_at_unix.is_some()
    }

    pub fn is_terminal(&self) -> bool {
        self.lifecycle.closed_at_unix.is_some() || self.lifecycle.merged_at_unix.is_some()
    }

    pub fn validate_facts(&self) -> Result<(), DomainError> {
        validate_request_facts(self)
    }
}

fn no_change_yet() -> DomainError {
    DomainError::conflict("request has no change yet")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestInvitee {
    pub request_id: String,
    pub user_id: String,
    pub invited_by_user_id: Option<String>,
    pub created_at_unix: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestEventKind {
    Started,
    Submitted,
    RevisionPushed,
    BaseRetargeted,
    Merged,
    Closed,
    Reopened,
    IdentityEdited,
    WorkStarted,
    WorkReleased,
    ChangeAttached,
    DiscussionResolved,
    DiscussionReopened,
    AutoMergeEnabled,
    AutoMergeCancelled,
    AutoMergeStopped,
    AutoMergeFulfilled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestIdentityAuditFact {
    pub title_sha256: String,
    pub title_byte_count: u64,
    pub description_sha256: String,
    pub description_byte_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestEventPayload {
    Started {
        identity: RequestIdentityAuditFact,
    },
    Submitted {
        head_oid: String,
    },
    RevisionPushed {
        old_head_oid: String,
        new_head_oid: String,
        note: Option<String>,
    },
    BaseRetargeted {
        old_base: super::RequestBase,
        landed_head_oid: String,
        main_oid: String,
    },
    Merged {
        head_oid: String,
        main_oid: String,
    },
    Closed {
        head_oid: Option<String>,
    },
    Reopened {
        head_oid: Option<String>,
    },
    IdentityEdited {
        before: RequestIdentityAuditFact,
        after: RequestIdentityAuditFact,
    },
    WorkStarted {},
    WorkReleased {},
    ChangeAttached {
        branch_name: String,
    },
    DiscussionResolved {
        discussion_id: String,
    },
    DiscussionReopened {
        discussion_id: String,
    },
    AutoMergeEnabled {
        intent_id: String,
        revision_id: String,
        head_oid: String,
    },
    AutoMergeCancelled {
        intent_id: String,
        revision_id: String,
        head_oid: String,
    },
    AutoMergeStopped {
        intent_id: String,
        revision_id: String,
        head_oid: String,
        reason: super::RequestAutoMergeStopReason,
    },
    AutoMergeFulfilled {
        intent_id: String,
        revision_id: String,
        head_oid: String,
        main_oid: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestEvent {
    pub id: String,
    pub request_id: String,
    pub actor_user_id: Option<String>,
    pub kind: RequestEventKind,
    pub position: u64,
    pub payload: RequestEventPayload,
    pub created_at_unix: u64,
}

impl RequestEvent {
    pub fn with_change_hidden(mut self, main_ancestor_oid: Option<&str>) -> Option<Self> {
        match &mut self.payload {
            RequestEventPayload::RevisionPushed { .. }
            | RequestEventPayload::BaseRetargeted { .. } => return None,
            RequestEventPayload::Closed { head_oid }
            | RequestEventPayload::Reopened { head_oid } => {
                *head_oid = main_ancestor_oid.map(str::to_string);
            }
            RequestEventPayload::Started { .. }
            | RequestEventPayload::Submitted { .. }
            | RequestEventPayload::Merged { .. }
            | RequestEventPayload::IdentityEdited { .. }
            | RequestEventPayload::WorkStarted {}
            | RequestEventPayload::WorkReleased {}
            | RequestEventPayload::ChangeAttached { .. }
            | RequestEventPayload::DiscussionResolved { .. }
            | RequestEventPayload::DiscussionReopened { .. }
            | RequestEventPayload::AutoMergeEnabled { .. }
            | RequestEventPayload::AutoMergeCancelled { .. }
            | RequestEventPayload::AutoMergeStopped { .. }
            | RequestEventPayload::AutoMergeFulfilled { .. } => {}
        }
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestTimelineMutation {
    pub request: Request,
    pub event: RequestEvent,
}

pub fn validate_request_facts(request: &Request) -> Result<(), DomainError> {
    match (&request.ask, &request.change) {
        (None, None) => {
            return Err(DomainError::conflict("a request needs an ask or a change"));
        }
        (_, Some(change)) => validate_request_change(request, change)?,
        (Some(_), None) => {}
    }
    if request.updated_at_unix < request.created_at_unix {
        return Err(DomainError::conflict(
            "request update time cannot precede creation time",
        ));
    }
    for (label, value) in [
        ("submission time", request.lifecycle.submitted_at_unix),
        ("close time", request.lifecycle.closed_at_unix),
        ("merge time", request.lifecycle.merged_at_unix),
    ] {
        if value
            .is_some_and(|value| value < request.created_at_unix || value > request.updated_at_unix)
        {
            return Err(DomainError::conflict(format!(
                "request {label} must be within its lifetime"
            )));
        }
    }

    if request.lifecycle.closed_by_user_id.is_some() && request.lifecycle.closed_at_unix.is_none() {
        return Err(DomainError::conflict(
            "an open request cannot have a closer",
        ));
    }
    if request.lifecycle.merged_by_user_id.is_some() && request.lifecycle.merged_at_unix.is_none() {
        return Err(DomainError::conflict(
            "an unmerged request cannot have a merger",
        ));
    }
    let merge_count = [
        request.lifecycle.merged_at_unix.is_some(),
        request.lifecycle.merged_head_oid.is_some(),
        request.lifecycle.merged_main_oid.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if merge_count != 0 && merge_count != 3 {
        return Err(DomainError::conflict(
            "merge time, head, and main oid must be set together",
        ));
    }
    if let Some(onto) = request.lifecycle.merged_onto_main_oid.as_deref()
        && (onto.is_empty()
            || request
                .lifecycle
                .merged_main_oid
                .as_deref()
                .is_none_or(|main| main == onto))
    {
        return Err(DomainError::conflict(
            "a merged request lands onto an earlier main commit",
        ));
    }
    if request.lifecycle.closed_at_unix.is_some() && request.lifecycle.merged_at_unix.is_some() {
        return Err(DomainError::conflict(
            "request cannot be both closed and merged",
        ));
    }
    if request.lifecycle.merged_at_unix.is_some() && !request.is_submitted() {
        return Err(DomainError::conflict(
            "merged requests must have been submitted",
        ));
    }
    if request.lifecycle.closed_at_unix.is_some()
        && !request.is_submitted()
        && request.ask.is_none()
    {
        return Err(DomainError::conflict(
            "an unsubmitted draft is deleted, not closed",
        ));
    }
    if request.lifecycle.close_reason.is_some() && request.lifecycle.closed_at_unix.is_none() {
        return Err(DomainError::conflict(
            "a close reason belongs to a closed request",
        ));
    }
    if request.lifecycle.closed_at_unix.is_some()
        && request.ask.is_some()
        && !request.is_submitted()
        && request.lifecycle.close_reason.is_none()
    {
        return Err(DomainError::conflict(
            "closing an asked request needs a reason",
        ));
    }
    if let Some(named) = &request.lifecycle.close_named_request_id {
        if !request
            .lifecycle
            .close_reason
            .is_some_and(RequestCloseReason::names_a_request)
        {
            return Err(DomainError::conflict(
                "only a request closed as completed or duplicate names another request",
            ));
        }
        if named == &request.id {
            return Err(DomainError::conflict("a request cannot name itself"));
        }
    }
    if request.is_submitted() && request.change.is_none() {
        return Err(DomainError::conflict(
            "a request needs a change before it is submitted",
        ));
    }
    if let Some(ask) = &request.ask {
        super::ask::validate_request_ask(ask)?;
        if ask.asked_at_unix > request.created_at_unix {
            return Err(DomainError::conflict(
                "a request cannot be asked after it was created",
            ));
        }
        if request.author_user_id.is_none() && !request.is_submitted() && request.change.is_some() {
            return Err(DomainError::conflict(
                "an unsubmitted change needs the person working on it",
            ));
        }
    }
    if let Some(submitted_at) = request.lifecycle.submitted_at_unix {
        for (label, terminal_at) in [
            ("close", request.lifecycle.closed_at_unix),
            ("merge", request.lifecycle.merged_at_unix),
        ] {
            if terminal_at.is_some_and(|terminal_at| terminal_at < submitted_at) {
                return Err(DomainError::conflict(format!(
                    "request {label} cannot precede submission"
                )));
            }
        }
    }
    Ok(())
}

fn validate_request_change(request: &Request, change: &RequestChange) -> Result<(), DomainError> {
    match &change.base {
        super::RequestBase::Main { .. }
            if change.stack_depth != 1
                || !matches!(
                    change.stack_status,
                    super::RequestStackStatus::Main
                        | super::RequestStackStatus::IntegrationConflict
                        | super::RequestStackStatus::NeedsMainUpdate
                ) =>
        {
            return Err(DomainError::conflict(
                "main requests require layer depth one",
            ));
        }
        super::RequestBase::Request {
            request_id,
            revision_id,
            head_oid,
        } if request_id.is_empty()
            || revision_id.is_empty()
            || head_oid.is_empty()
            || request_id == &request.id
            || change.stack_depth < 2
            || change.stack_depth > super::REQUEST_STACK_MAX_DEPTH
            || change.stack_status == super::RequestStackStatus::Main =>
        {
            return Err(DomainError::conflict("invalid request parent pin"));
        }
        super::RequestBase::Main { .. } | super::RequestBase::Request { .. } => {}
    }
    if change.base_version == 0 || change.base.review_base_oid().is_empty() {
        return Err(DomainError::conflict(
            "request requires a versioned review base",
        ));
    }
    if change.branch_name.is_empty() || change.head_oid.is_empty() {
        return Err(DomainError::conflict(
            "a request change needs its branch and head",
        ));
    }
    Ok(())
}
