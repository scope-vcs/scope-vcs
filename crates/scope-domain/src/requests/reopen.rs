use super::{
    Request, RequestActor, RequestBase, RequestEvent, RequestEventKind, RequestEventPayload,
    RequestParentGitFacts, RequestStackStatus, RequestState, RequestTimelineMutation,
    advance_request_activity, ask::ensure_below_public_open_ask_limit, ensure_event_id_available,
    ensure_request_matches, lifecycle::ensure_below_public_working_request_limit,
    refresh_request_stack, validate_required,
};
use crate::error::DomainError;

#[derive(Clone, Debug)]
pub struct ReopenRequestFacts {
    pub event_id_exists: bool,
    pub public_working_request_count: usize,
    pub public_open_ask_count: usize,
    pub expected_head_oid: Option<String>,
    pub expected_base_version: Option<u64>,
    pub head_readable: bool,
    pub parent_pin: Option<ReopenParentPin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReopenParentPin {
    pub parent_head_oid: String,
    pub parent_contains_pin: bool,
}

#[derive(Clone, Debug)]
pub struct ReopenRequestInput {
    pub request_id: String,
    pub actor_user_id: String,
    pub event_id: String,
    pub now_unix: u64,
}

pub const UNREADABLE_REOPEN_HEAD_MESSAGE: &str =
    "this request's change can no longer be read; start a new request";

pub fn reopen_request(
    mut request: Request,
    actor: RequestActor<'_>,
    parent: Option<&Request>,
    facts: ReopenRequestFacts,
    input: ReopenRequestInput,
) -> Result<RequestTimelineMutation, DomainError> {
    validate_required("request id", &input.request_id)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("event id", &input.event_id)?;
    ensure_request_matches(&request, &input.request_id)?;
    if !actor.policy(&request, &input.actor_user_id).exact_visible {
        return Err(DomainError::not_found("request not found"));
    }
    let actor_is_maintainer = actor.access.is_maintainer();
    ensure_request_reopen_allowed(&request, &input.actor_user_id, actor_is_maintainer)?;
    let change = request.change.as_ref();
    if change.map(|change| change.head_oid.as_str()) != facts.expected_head_oid.as_deref()
        || change.map(|change| change.base_version) != facts.expected_base_version
    {
        return Err(DomainError::conflict(
            "request changed while reopening; retry",
        ));
    }
    ensure_event_id_available(facts.event_id_exists)?;
    if !actor_is_maintainer {
        if request.change.is_some() {
            ensure_below_public_working_request_limit(facts.public_working_request_count)?;
        } else {
            ensure_below_public_open_ask_limit(facts.public_open_ask_count)?;
        }
    }
    if !facts.head_readable {
        return Err(DomainError::conflict(UNREADABLE_REOPEN_HEAD_MESSAGE));
    }
    request.lifecycle.closed_at_unix = None;
    request.lifecycle.closed_by_user_id = None;
    request.lifecycle.close_reason = None;
    request.lifecycle.close_named_request_id = None;
    request.updated_at_unix = input.now_unix;
    let mut request = restack_on_parent(request, parent, facts.parent_pin, input.now_unix)?;
    let position = advance_request_activity(&mut request)?;
    request.validate_facts()?;
    let event = RequestEvent {
        id: input.event_id,
        request_id: request.id.clone(),
        actor_user_id: Some(input.actor_user_id),
        kind: RequestEventKind::Reopened,
        position,
        payload: RequestEventPayload::Reopened {
            head_oid: request.head_oid().map(str::to_string),
        },
        created_at_unix: input.now_unix,
    };
    Ok(RequestTimelineMutation { request, event })
}

fn restack_on_parent(
    request: Request,
    parent: Option<&Request>,
    parent_pin: Option<ReopenParentPin>,
    now_unix: u64,
) -> Result<Request, DomainError> {
    if request
        .change
        .as_ref()
        .is_none_or(|change| matches!(change.base, RequestBase::Main { .. }))
    {
        return Ok(request);
    }
    let parent = parent.ok_or_else(|| DomainError::conflict("request parent is unavailable"))?;
    let parent_contains_pin = match parent_pin {
        _ if parent.state() == RequestState::Closed => true,
        Some(pin) if Some(pin.parent_head_oid.as_str()) == parent.head_oid() => {
            pin.parent_contains_pin
        }
        _ => {
            return Err(DomainError::conflict(
                "request parent changed while reopening; retry",
            ));
        }
    };
    let integration_conflict =
        request.change()?.stack_status == RequestStackStatus::IntegrationConflict;
    Ok(refresh_request_stack(
        request,
        Some(parent),
        RequestParentGitFacts {
            parent_contains_pin,
            ancestor_blocked: parent.change()?.stack_status.requires_restack(),
            integration_conflict,
        },
        now_unix,
    )?
    .request)
}

pub fn reopened_onto_landed_parent<'a>(
    request: &Request,
    parent: Option<&'a Request>,
) -> Option<&'a Request> {
    parent.filter(|parent| {
        request
            .change
            .as_ref()
            .and_then(|change| change.base.parent_request_id())
            == Some(parent.id.as_str())
            && parent.state() == RequestState::Merged
    })
}

pub fn ensure_request_reopen_allowed(
    request: &Request,
    actor_user_id: &str,
    actor_is_maintainer: bool,
) -> Result<(), DomainError> {
    let actor_is_author = request.is_author(actor_user_id)
        || request
            .ask
            .as_ref()
            .is_some_and(|ask| ask.is_asked_by(actor_user_id));
    if !actor_is_author && !actor_is_maintainer {
        return Err(DomainError::forbidden(
            "request author, asker, or repo maintainer required",
        ));
    }
    match request.state() {
        RequestState::Merged => Err(DomainError::conflict("a merged request stays merged")),
        RequestState::Asked | RequestState::Draft | RequestState::Open => {
            Err(DomainError::conflict("request is not closed"))
        }
        RequestState::Closed
            if actor_is_maintainer || request.closed_by_user_id() == Some(actor_user_id) =>
        {
            Ok(())
        }
        RequestState::Closed => Err(DomainError::forbidden(
            "only a repo maintainer can reopen a request a maintainer closed",
        )),
    }
}

#[cfg(test)]
mod tests;
