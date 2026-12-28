use super::{
    Request, RequestActor, RequestCloseReason, RequestEvent, RequestEventKind, RequestEventPayload,
    RequestState, RequestTimelineMutation, RequestViewer, advance_request_activity,
    ensure_event_id_available, request_policy, validate_required,
};
use crate::{
    error::DomainError,
    repository::access::RepositoryAccess,
    views::{ViewId, Views},
};
use std::collections::BTreeMap;

pub const REQUEST_RESOLVES_LIMIT: usize = 20;
pub const NAMED_REQUEST_NOT_FOUND: &str = "the request you named was not found";
pub(super) const RESOLVE_INSTEAD_OF_ATTACHING: &str =
    "start a request of your own with --resolves instead";

pub fn ensure_named_requests_within_limit(named: usize) -> Result<(), DomainError> {
    if named > REQUEST_RESOLVES_LIMIT {
        return Err(DomainError::invalid_input(format!(
            "name at most {REQUEST_RESOLVES_LIMIT} requests at a time"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestLink {
    pub resolving_request_id: String,
    pub resolved_request_id: String,
    pub created_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedRequest {
    id: String,
    repo_id: String,
    handle: String,
}

impl NamedRequest {
    pub fn seen_by_actor(
        request: &Request,
        actor: RequestActor<'_>,
        actor_user_id: &str,
    ) -> Result<Self, DomainError> {
        if !actor.policy(request, actor_user_id).exact_visible {
            return Err(DomainError::not_found(NAMED_REQUEST_NOT_FOUND));
        }
        Ok(Self {
            id: request.id.clone(),
            repo_id: request.repo_id.clone(),
            handle: request.handle(),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn named_by(&self, request: &Request, itself: &str) -> Result<&str, DomainError> {
        if self.repo_id != request.repo_id {
            return Err(DomainError::not_found(NAMED_REQUEST_NOT_FOUND));
        }
        if self.id == request.id {
            return Err(DomainError::invalid_input(itself));
        }
        Ok(&self.id)
    }
}

#[derive(Clone, Debug)]
pub struct EditRequestLinksInput {
    pub actor_user_id: String,
    pub resolve: Vec<NamedRequest>,
    pub stop_resolving: Vec<NamedRequest>,
    pub now_unix: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestLinksMutation {
    pub added: Vec<RequestLink>,
    pub removed: Vec<RequestLink>,
}

pub fn edit_request_links(
    request: &Request,
    actor: RequestActor<'_>,
    resolves: &[RequestLink],
    input: EditRequestLinksInput,
) -> Result<RequestLinksMutation, DomainError> {
    validate_required("actor user id", &input.actor_user_id)?;
    if !actor
        .permissions(request, &input.actor_user_id)
        .can_edit_links
    {
        return Err(DomainError::forbidden(
            "only a request's author or a maintainer can change what it resolves",
        ));
    }
    if input.resolve.is_empty() && input.stop_resolving.is_empty() {
        return Err(DomainError::invalid_input(
            "name a request to resolve or to stop resolving",
        ));
    }
    let mut mutation = RequestLinksMutation::default();
    for named in &input.stop_resolving {
        let resolved_id = named.named_by(request, "a request cannot resolve itself")?;
        let link = resolves
            .iter()
            .find(|link| link.resolved_request_id == resolved_id)
            .filter(|link| !mutation.removed.contains(link))
            .ok_or_else(|| {
                DomainError::conflict(format!("this request does not resolve {}", named.handle))
            })?;
        mutation.removed.push(link.clone());
    }
    for named in &input.resolve {
        let resolved_id = named.named_by(request, "a request cannot resolve itself")?;
        if resolves
            .iter()
            .chain(&mutation.added)
            .any(|link| link.resolved_request_id == resolved_id)
        {
            return Err(DomainError::conflict(format!(
                "this request already resolves {}",
                named.handle
            )));
        }
        mutation.added.push(RequestLink {
            resolving_request_id: request.id.clone(),
            resolved_request_id: resolved_id.to_string(),
            created_at_unix: input.now_unix,
        });
    }
    if resolves.len() + mutation.added.len() - mutation.removed.len() > REQUEST_RESOLVES_LIMIT {
        return Err(DomainError::conflict(format!(
            "a request can resolve at most {REQUEST_RESOLVES_LIMIT} requests"
        )));
    }
    Ok(mutation)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedRequest {
    pub request: Request,
    pub viewer_is_invitee: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredRequestLinks {
    pub approaches: BTreeMap<String, ApproachRevisions>,
    pub links: Vec<RequestLink>,
    pub requests: Vec<LinkedRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApproachRevisions {
    pub current: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleLinkedRequest {
    pub approach: Option<ApproachRevisions>,
    pub request: Request,
    pub viewer_is_invitee: bool,
    viewer_reads_change: bool,
}

impl VisibleLinkedRequest {
    pub fn readable_change(&self) -> Option<&Request> {
        self.viewer_reads_change.then_some(&self.request)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestLinks {
    pub alternatives: Vec<VisibleLinkedRequest>,
    pub resolves: Vec<VisibleLinkedRequest>,
    pub resolved_by: Vec<VisibleLinkedRequest>,
    pub close_named: Option<VisibleLinkedRequest>,
}

impl RequestLinks {
    pub fn shown(&self) -> impl Iterator<Item = &VisibleLinkedRequest> {
        self.resolves
            .iter()
            .chain(&self.resolved_by)
            .chain(&self.alternatives)
            .chain(&self.close_named)
    }
}

impl StoredRequestLinks {
    pub fn seen_by(
        mut self,
        request: &Request,
        access: &RepositoryAccess,
        viewer_user_id: Option<&str>,
        views: &Views,
    ) -> RequestLinks {
        let visible = self
            .requests
            .into_iter()
            .filter(|linked| linked.request.repo_id == request.repo_id)
            .filter_map(|linked| {
                let viewer =
                    RequestViewer::new(access.clone(), viewer_user_id, linked.viewer_is_invitee);
                let policy = request_policy(&linked.request, viewer, views);
                policy.exact_visible.then(|| {
                    let id = linked.request.id.clone();
                    let visible = VisibleLinkedRequest {
                        approach: self
                            .approaches
                            .remove(&id)
                            .filter(|_| policy.change_visible),
                        request: if policy.change_visible {
                            linked.request
                        } else {
                            linked.request.with_change_hidden()
                        },
                        viewer_is_invitee: linked.viewer_is_invitee,
                        viewer_reads_change: policy.change_visible,
                    };
                    (id, visible)
                })
            })
            .collect::<BTreeMap<_, _>>();
        self.links.sort_by(|left, right| {
            (
                left.created_at_unix,
                &left.resolving_request_id,
                &left.resolved_request_id,
            )
                .cmp(&(
                    right.created_at_unix,
                    &right.resolving_request_id,
                    &right.resolved_request_id,
                ))
        });
        let mut links = RequestLinks {
            alternatives: visible
                .values()
                .filter(|linked| linked.approach.is_some())
                .cloned()
                .collect(),
            close_named: request
                .close_named_request_id()
                .and_then(|id| visible.get(id).cloned()),
            ..RequestLinks::default()
        };
        for link in &self.links {
            if link.resolving_request_id == request.id
                && let Some(resolved) = visible.get(&link.resolved_request_id)
            {
                links.resolves.push(resolved.clone());
            }
            if link.resolved_request_id == request.id
                && let Some(resolving) = visible.get(&link.resolving_request_id)
            {
                links.resolved_by.push(resolving.clone());
            }
        }
        links
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestResolutionRollup {
    pub total: u64,
    pub merged: u64,
    pub open: u64,
}

impl RequestResolutionRollup {
    pub fn of(resolving_states: impl IntoIterator<Item = RequestState>) -> Self {
        resolving_states
            .into_iter()
            .fold(Self::default(), |mut rollup, state| {
                rollup.total += 1;
                match state {
                    RequestState::Merged => rollup.merged += 1,
                    RequestState::Closed => {}
                    RequestState::Asked | RequestState::Draft | RequestState::Open => {
                        rollup.open += 1;
                    }
                }
                rollup
            })
    }

    pub fn is_fulfilled(self) -> bool {
        self.open == 0 && self.merged > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvingRequestSummary {
    pub id: String,
    pub repo_id: String,
    pub view: ViewId,
    pub state: RequestState,
    pub merged_by_user_id: Option<String>,
}

pub fn can_close_resolved_by_merge(resolved: &Request, merged: &Request, views: &Views) -> bool {
    resolved.state() == RequestState::Asked
        && resolved.change.is_none()
        && resolved.repo_id == merged.repo_id
        && views.may_read_view(&resolved.view, &merged.view)
}

#[derive(Clone, Debug)]
pub struct CloseResolvedRequestInput {
    pub merged_request_id: String,
    pub event_id: String,
    pub event_id_exists: bool,
    pub now_unix: u64,
}

pub fn close_request_resolved_by_merge(
    mut resolved: Request,
    resolving: &[ResolvingRequestSummary],
    views: &Views,
    input: CloseResolvedRequestInput,
) -> Result<Option<RequestTimelineMutation>, DomainError> {
    validate_required("event id", &input.event_id)?;
    let Some(merged) = resolving
        .iter()
        .find(|request| request.id == input.merged_request_id)
        .filter(|request| request.state == RequestState::Merged)
    else {
        return Err(DomainError::conflict(
            "only a merged resolving request closes what it resolves",
        ));
    };
    if resolved.state() != RequestState::Asked
        || resolved.change.is_some()
        || !views.may_read_view(&resolved.view, &merged.view)
        || resolving
            .iter()
            .any(|request| request.repo_id != resolved.repo_id)
        || !RequestResolutionRollup::of(
            resolving
                .iter()
                .filter(|request| views.may_read_view(&resolved.view, &request.view))
                .map(|request| request.state),
        )
        .is_fulfilled()
    {
        return Ok(None);
    }
    ensure_event_id_available(input.event_id_exists)?;
    let closed_by_user_id = merged.merged_by_user_id.clone();
    resolved.lifecycle.closed_at_unix = Some(input.now_unix);
    resolved.lifecycle.closed_by_user_id = closed_by_user_id.clone();
    resolved.lifecycle.close_reason = Some(RequestCloseReason::Completed);
    resolved.lifecycle.close_named_request_id = Some(merged.id.clone());
    resolved.updated_at_unix = resolved.updated_at_unix.max(input.now_unix);
    let position = advance_request_activity(&mut resolved)?;
    resolved.validate_facts()?;
    let event = RequestEvent {
        id: input.event_id,
        request_id: resolved.id.clone(),
        actor_user_id: closed_by_user_id,
        kind: RequestEventKind::Closed,
        position,
        payload: RequestEventPayload::Closed { head_oid: None },
        created_at_unix: input.now_unix,
    };
    Ok(Some(RequestTimelineMutation {
        request: resolved,
        event,
    }))
}
