use super::{
    Request, RequestBase, RequestEvent, RequestEventKind, RequestEventPayload, RequestRevision,
    RequestState, advance_request_activity,
};
use crate::{
    error::DomainError,
    views::{ViewId, Views},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const REQUEST_STACK_MAX_ANCESTORS: u32 = 32;
pub const REQUEST_STACK_MAX_DEPTH: u32 = REQUEST_STACK_MAX_ANCESTORS + 1;

macro_rules! request_stack_statuses {
    ($($status:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum RequestStackStatus {
            $($status),+
        }

        impl RequestStackStatus {
            pub const ALL: &'static [Self] = &[$(Self::$status),+];
        }
    };
}

request_stack_statuses! {
    Main,
    WaitingForParent,
    ParentExtended,
    ParentRewritten,
    ParentClosed,
    AncestorBlocked,
    IntegrationConflict,
    NeedsMainUpdate,
}

impl RequestStackStatus {
    pub const fn requires_restack(self) -> bool {
        self.auto_merge_stop_reason().is_some()
    }

    pub const fn auto_merge_stop_reason(self) -> Option<super::RequestAutoMergeStopReason> {
        use super::RequestAutoMergeStopReason;
        match self {
            Self::Main | Self::WaitingForParent | Self::ParentExtended => None,
            Self::ParentRewritten => Some(RequestAutoMergeStopReason::ParentRewritten),
            Self::ParentClosed => Some(RequestAutoMergeStopReason::ParentClosed),
            Self::AncestorBlocked => Some(RequestAutoMergeStopReason::AncestorBlocked),
            Self::IntegrationConflict => Some(RequestAutoMergeStopReason::MergeConflict),
            Self::NeedsMainUpdate => Some(RequestAutoMergeStopReason::NeedsMainUpdate),
        }
    }

    pub fn depends_on_view_main(self, views: &Views, view: &ViewId) -> bool {
        self == Self::Main && !views.is_full(view)
    }

    pub fn containing_view_main(
        self,
        views: &Views,
        view: &ViewId,
        contains_view_main: bool,
    ) -> Self {
        if self.depends_on_view_main(views, view) {
            self.containing_restricted_main(contains_view_main)
        } else {
            self
        }
    }

    fn containing_restricted_main(self, contains_view_main: bool) -> Self {
        if self == Self::Main && !contains_view_main {
            Self::NeedsMainUpdate
        } else {
            self
        }
    }

    pub const fn blocking_reason(self) -> Option<&'static str> {
        match self {
            Self::Main => None,
            Self::WaitingForParent | Self::ParentExtended => Some("parent request must land first"),
            Self::ParentRewritten => Some("parent no longer contains the pinned revision"),
            Self::ParentClosed => Some("parent request is closed"),
            Self::AncestorBlocked => Some("an ancestor request is blocked"),
            Self::IntegrationConflict => Some("request integration conflicts with main"),
            Self::NeedsMainUpdate => Some("request must contain the latest view main"),
        }
    }

    pub const fn merge_refusal(self) -> Option<&'static str> {
        match self {
            Self::NeedsMainUpdate => {
                Some("Request view main moved. Run scope request restack, then scope request push.")
            }
            Self::Main
            | Self::WaitingForParent
            | Self::ParentExtended
            | Self::ParentRewritten
            | Self::ParentClosed
            | Self::AncestorBlocked
            | Self::IntegrationConflict => self.blocking_reason(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestViewMains(BTreeMap<ViewId, String>);

impl RequestViewMains {
    pub fn new(views: &Views, main_oids: impl IntoIterator<Item = (ViewId, String)>) -> Self {
        Self(
            main_oids
                .into_iter()
                .filter(|(view, _)| !views.is_full(view))
                .collect(),
        )
    }

    pub fn stack_status(
        &self,
        view: &ViewId,
        contained_main_oid: &str,
        recorded: RequestStackStatus,
        awaits_change: bool,
    ) -> RequestStackStatus {
        if awaits_change {
            return recorded;
        }
        let contains_view_main = self
            .0
            .get(view)
            .is_none_or(|main_oid| main_oid == contained_main_oid);
        recorded.containing_restricted_main(contains_view_main)
    }
}

pub fn validate_request_stack_base(
    child_id: &str,
    repo_id: &str,
    view: &ViewId,
    base: &RequestBase,
    ancestors: &[Request],
    parent_current_revision: Option<&RequestRevision>,
) -> Result<u32, DomainError> {
    let RequestBase::Request {
        request_id,
        revision_id,
        head_oid,
    } = base
    else {
        if !ancestors.is_empty() {
            return Err(DomainError::conflict("main base cannot have ancestors"));
        }
        return Ok(1);
    };
    if ancestors.is_empty() || ancestors.len() > REQUEST_STACK_MAX_ANCESTORS as usize {
        return Err(DomainError::conflict(
            "request stack requires a complete ancestry of at most 32 parents",
        ));
    }
    let parent = &ancestors[0];
    let revision = parent_current_revision
        .ok_or_else(|| DomainError::conflict("parent requires a saved current revision"))?;
    if parent.state() != RequestState::Open
        || !parent.has_pushed_change()
        || parent.id != *request_id
        || revision.id != *revision_id
        || revision.request_id != parent.id
        || revision.new_head_oid != *head_oid
        || parent.head_oid() != Some(head_oid.as_str())
    {
        return Err(DomainError::conflict(
            "parent pin must name an open parent's current saved revision",
        ));
    }
    let mut seen = BTreeSet::from([child_id]);
    for (index, ancestor) in ancestors.iter().enumerate() {
        if ancestor.repo_id != repo_id
            || &ancestor.view != view
            || !seen.insert(ancestor.id.as_str())
        {
            return Err(DomainError::conflict(
                "request stack must be acyclic within the same repository and view",
            ));
        }
        match (&ancestor.change()?.base, ancestors.get(index + 1)) {
            (RequestBase::Request { request_id, .. }, Some(next)) if request_id == &next.id => {}
            (RequestBase::Main { .. }, None) => {}
            _ => {
                return Err(DomainError::conflict(
                    "request stack ancestry is incomplete",
                ));
            }
        }
    }
    Ok(ancestors.len() as u32 + 1)
}

pub(super) fn validate_request_base_selection(
    base: &RequestBase,
    stack_depth: Option<u32>,
    git_facts: &super::RequestRevisionGitFacts,
) -> Result<u32, DomainError> {
    match base {
        RequestBase::Request { .. } => {
            let depth = stack_depth
                .filter(|depth| (2..=REQUEST_STACK_MAX_DEPTH).contains(depth))
                .ok_or_else(|| {
                    DomainError::conflict("parent selection requires a validated stack depth")
                })?;
            if !git_facts.contains_old_head
                && !(git_facts.contained_main_oid.is_some()
                    && git_facts.contained_main_descends_from_base)
            {
                return Err(DomainError::conflict(
                    "base selection must preserve accepted main ancestry",
                ));
            }
            Ok(depth)
        }
        RequestBase::Main { review_base_oid } => {
            if stack_depth.is_some() {
                return Err(DomainError::conflict(
                    "main selection derives its stack depth",
                ));
            }
            if review_base_oid.is_empty()
                || git_facts.contained_main_oid.as_deref() != Some(review_base_oid.as_str())
                || !git_facts.contained_main_descends_from_base
            {
                return Err(DomainError::conflict(
                    "main selection requires a containing main ancestor",
                ));
            }
            Ok(1)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestParentGitFacts {
    pub parent_contains_pin: bool,
    pub ancestor_blocked: bool,
    pub integration_conflict: bool,
}

pub fn classify_request_stack(
    base: &RequestBase,
    parent: Option<&Request>,
    facts: RequestParentGitFacts,
) -> Result<RequestStackStatus, DomainError> {
    let RequestBase::Request {
        request_id,
        head_oid,
        ..
    } = base
    else {
        return Ok(RequestStackStatus::Main);
    };
    let parent = parent
        .filter(|parent| parent.id == *request_id)
        .ok_or_else(|| DomainError::conflict("request parent is unavailable"))?;
    if parent.state() == RequestState::Closed {
        return Ok(RequestStackStatus::ParentClosed);
    }
    if !facts.parent_contains_pin {
        return Ok(RequestStackStatus::ParentRewritten);
    }
    if facts.ancestor_blocked {
        return Ok(RequestStackStatus::AncestorBlocked);
    }
    if facts.integration_conflict {
        return Ok(RequestStackStatus::IntegrationConflict);
    }
    Ok(if parent.head_oid() == Some(head_oid.as_str()) {
        RequestStackStatus::WaitingForParent
    } else {
        RequestStackStatus::ParentExtended
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestStackRefreshEffects {
    pub stop_auto_merge: Option<super::RequestAutoMergeStopReason>,
    pub reactivate_attention: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestStackRefreshMutation {
    pub request: Request,
    pub effects: RequestStackRefreshEffects,
}

pub fn mark_request_integration_conflict(
    mut request: Request,
    expected_head_oid: &str,
    expected_base_version: u64,
    now_unix: u64,
) -> Result<RequestStackRefreshMutation, DomainError> {
    let terminal = request.is_terminal();
    let change = request.change_mut()?;
    if terminal
        || change.head_oid != expected_head_oid
        || change.base_version != expected_base_version
    {
        return Err(DomainError::conflict("request integration context changed"));
    }
    let changed = change.stack_status != RequestStackStatus::IntegrationConflict;
    change.stack_status = RequestStackStatus::IntegrationConflict;
    request.updated_at_unix = request.updated_at_unix.max(now_unix);
    if changed {
        advance_request_activity(&mut request)?;
    }
    request.validate_facts()?;
    Ok(RequestStackRefreshMutation {
        request,
        effects: RequestStackRefreshEffects {
            stop_auto_merge: Some(super::RequestAutoMergeStopReason::MergeConflict),
            reactivate_attention: changed,
        },
    })
}

pub fn refresh_request_stack(
    mut request: Request,
    parent: Option<&Request>,
    facts: RequestParentGitFacts,
    now_unix: u64,
) -> Result<RequestStackRefreshMutation, DomainError> {
    if matches!(request.change()?.base, RequestBase::Main { .. }) {
        return Ok(RequestStackRefreshMutation {
            request,
            effects: RequestStackRefreshEffects {
                stop_auto_merge: None,
                reactivate_attention: false,
            },
        });
    }
    let parent = parent.ok_or_else(|| DomainError::conflict("request parent is unavailable"))?;
    if parent.repo_id != request.repo_id || parent.view != request.view {
        return Err(DomainError::conflict(
            "request parent must share the repository and view",
        ));
    }
    let status = classify_request_stack(&request.change()?.base, Some(parent), facts)?;
    let depth = parent
        .change()?
        .stack_depth
        .checked_add(1)
        .filter(|depth| *depth <= REQUEST_STACK_MAX_DEPTH)
        .ok_or_else(|| DomainError::conflict("request stack exceeds 32 ancestors"))?;
    let change = request.change_mut()?;
    let depth_changed = change.stack_depth != depth;
    let status_changed = change.stack_status != status;
    let reactivate_attention = status_changed && status.requires_restack();
    if depth_changed || status_changed {
        change.stack_status = status;
        change.stack_depth = depth;
        request.updated_at_unix = request.updated_at_unix.max(now_unix);
        if reactivate_attention {
            advance_request_activity(&mut request)?;
        }
        request.validate_facts()?;
    }
    Ok(RequestStackRefreshMutation {
        request,
        effects: RequestStackRefreshEffects {
            stop_auto_merge: status.auto_merge_stop_reason(),
            reactivate_attention,
        },
    })
}

#[derive(Clone, Debug)]
pub struct RetargetRequestAfterParentMergeInput {
    pub parent_head_oid: String,
    pub event_id: String,
    pub now_unix: u64,
    pub parent_contains_pin: bool,
    pub main_contains_pin: bool,
    pub contained_main_oid: Option<String>,
    pub accepted_view_main_oid: Option<String>,
    pub contained_main_descends_from_ancestor: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRetargetEffects {
    pub rebind_check_context: bool,
    pub preserve_auto_merge_intent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRetargetMutation {
    pub request: Request,
    pub event: RequestEvent,
    pub effects: RequestRetargetEffects,
}

pub fn retarget_request_after_parent_merge(
    mut child: Request,
    parent: &Request,
    input: RetargetRequestAfterParentMergeInput,
    views: &Views,
) -> Result<RequestRetargetMutation, DomainError> {
    let RequestBase::Request {
        request_id,
        head_oid,
        ..
    } = &child.change()?.base
    else {
        return Err(DomainError::conflict("request has no parent pin"));
    };
    if child.is_terminal()
        || parent.id != *request_id
        || parent.repo_id != child.repo_id
        || parent.view != child.view
        || parent.state() != RequestState::Merged
        || parent.lifecycle.merged_head_oid.as_deref() != Some(input.parent_head_oid.as_str())
        || !input.parent_contains_pin
    {
        return Err(DomainError::conflict(
            "only a containing parent merge can retarget an active child",
        ));
    }
    super::validate_required("retarget event id", &input.event_id)?;
    let needs_main_update = if views.is_full(&child.view) {
        !input.main_contains_pin
    } else {
        let accepted_view_main_oid = input.accepted_view_main_oid.as_deref().ok_or_else(|| {
            DomainError::conflict("restricted child retarget requires accepted view main")
        })?;
        super::validate_required("accepted view main oid", accepted_view_main_oid)?;
        input.contained_main_oid.as_deref() != Some(accepted_view_main_oid)
            || !input.contained_main_descends_from_ancestor
    };
    let landed_head_oid = parent
        .lifecycle
        .merged_head_oid
        .clone()
        .ok_or_else(|| DomainError::conflict("parent merge head is missing"))?;
    let main_oid = parent
        .lifecycle
        .merged_main_oid
        .clone()
        .ok_or_else(|| DomainError::conflict("parent merge main is missing"))?;
    let review_base_oid = head_oid.clone();
    let change = child.change_mut()?;
    let old_base = std::mem::replace(&mut change.base, RequestBase::Main { review_base_oid });
    change.base_version = change
        .base_version
        .checked_add(1)
        .ok_or_else(|| DomainError::conflict("request base version overflow"))?;
    if needs_main_update {
        change.stack_status = RequestStackStatus::NeedsMainUpdate;
    } else if change.stack_status != RequestStackStatus::IntegrationConflict {
        change.stack_status = RequestStackStatus::Main;
    }
    change.stack_depth = 1;
    if input.contained_main_descends_from_ancestor
        && let Some(oid) = input.contained_main_oid
    {
        change.main_ancestor_oid = oid;
    }

    child.updated_at_unix = input.now_unix;
    let position = advance_request_activity(&mut child)?;
    child.validate_facts()?;
    let event = RequestEvent {
        id: input.event_id,
        request_id: child.id.clone(),
        actor_user_id: parent.lifecycle.merged_by_user_id.clone(),
        kind: RequestEventKind::BaseRetargeted,
        position,
        payload: RequestEventPayload::BaseRetargeted {
            old_base,
            landed_head_oid,
            main_oid,
        },
        created_at_unix: input.now_unix,
    };
    Ok(RequestRetargetMutation {
        request: child,
        event,
        effects: RequestRetargetEffects {
            rebind_check_context: true,
            preserve_auto_merge_intent: !needs_main_update,
        },
    })
}

#[cfg(test)]
mod tests;
