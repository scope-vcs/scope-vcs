use super::{
    GitHubPullRequest, Request, RequestActor, RequestEvent, RequestEventKind, RequestEventPayload,
    RequestState, validate_required,
};
use crate::{error::DomainError, github::connection::GitHubConnection};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestLifecycleMutation {
    pub request: Request,
    pub events: Vec<RequestEvent>,
}

#[derive(Clone, Debug)]
pub struct SubmitRequestInput {
    pub request_id: String,
    pub actor_user_id: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeRequestLanding<'a> {
    NativeMerge,
    ContainingMain { contains_request_head: bool },
    GitHubMerge(GitHubMergeLanding<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitHubMergeLanding<'a> {
    pub connection: Option<&'a GitHubConnection>,
    pub pull_request: Option<&'a GitHubPullRequest>,
    pub commit_in_main: &'a str,
}

impl GitHubMergeLanding<'_> {
    pub fn lands(self, request: &Request) -> bool {
        self.pull_request
            .filter(|pull_request| {
                self.connection.is_some_and(|connection| {
                    pull_request.destination.is_connected_through(connection)
                })
            })
            .and_then(|pull_request| pull_request.merge_of(request))
            .is_some_and(|merge| merge.merge_commit_oid == self.commit_in_main)
    }
}

#[derive(Clone, Debug)]
pub struct MergeRequestInput<'a> {
    pub request_id: String,
    pub actor_user_id: String,
    pub actor_is_maintainer: bool,
    pub landing: MergeRequestLanding<'a>,
    pub merged_head_oid: String,
    pub merged_main_oid: String,
    pub merged_onto_main_oid: Option<String>,
    pub merged_event_id: String,
    pub now_unix: u64,
}

pub fn submit_request(
    request: &Request,
    actor: RequestActor<'_>,
    input: SubmitRequestInput,
) -> Result<RequestLifecycleMutation, DomainError> {
    validate_command(request, &input.request_id, &input.actor_user_id)?;
    validate_required("request event id", &input.event_id)?;
    if !request.is_author(&input.actor_user_id) {
        return Err(DomainError::forbidden(
            "only the request author can submit it",
        ));
    }
    if !request.state().is_unsubmitted() {
        return Err(DomainError::conflict("request has already been submitted"));
    }
    if !actor.permissions(request, &input.actor_user_id).can_submit {
        return Err(DomainError::forbidden("request submission access required"));
    }
    let Some(change) = request.change.as_ref().filter(|change| change.is_pushed()) else {
        return Err(DomainError::conflict(
            "request branch must be pushed before submission",
        ));
    };

    let mut next = request.clone();
    next.lifecycle.submitted_at_unix = Some(input.now_unix);
    next.updated_at_unix = input.now_unix;
    let event = append_event(
        &mut next,
        input.event_id,
        input.actor_user_id,
        RequestEventKind::Submitted,
        RequestEventPayload::Submitted {
            head_oid: change.head_oid.clone(),
        },
        input.now_unix,
    )?;
    next.validate_facts()?;
    Ok(RequestLifecycleMutation {
        request: next,
        events: vec![event],
    })
}

pub fn merge_request(
    request: &Request,
    input: MergeRequestInput<'_>,
) -> Result<RequestLifecycleMutation, DomainError> {
    validate_command(request, &input.request_id, &input.actor_user_id)?;
    validate_required("merged event id", &input.merged_event_id)?;
    validate_required("merged head oid", &input.merged_head_oid)?;
    validate_required("merged main oid", &input.merged_main_oid)?;
    if !input.actor_is_maintainer {
        return Err(DomainError::forbidden("repo maintainer required"));
    }
    if request.state() != RequestState::Open {
        return Err(DomainError::conflict("only open requests can be merged"));
    }
    super::merge_gate::validate_request_merge_execution(request, input.landing)?;
    if request.head_oid() != Some(input.merged_head_oid.as_str()) {
        return Err(DomainError::conflict(
            "request branch changed before merge completed",
        ));
    }

    let mut next = request.clone();
    next.change_mut()?.stack_status = super::RequestStackStatus::Main;
    next.lifecycle.merged_at_unix = Some(input.now_unix);
    next.lifecycle.merged_by_user_id = Some(input.actor_user_id.clone());
    next.lifecycle.merged_head_oid = Some(input.merged_head_oid.clone());
    next.lifecycle.merged_main_oid = Some(input.merged_main_oid.clone());
    next.lifecycle.merged_onto_main_oid = input.merged_onto_main_oid;
    next.updated_at_unix = input.now_unix;
    let event = append_event(
        &mut next,
        input.merged_event_id,
        input.actor_user_id,
        RequestEventKind::Merged,
        RequestEventPayload::Merged {
            head_oid: input.merged_head_oid,
            main_oid: input.merged_main_oid,
        },
        input.now_unix,
    )?;
    next.validate_facts()?;
    Ok(RequestLifecycleMutation {
        request: next,
        events: vec![event],
    })
}

pub fn lands_with_main(request: &Request) -> bool {
    request.state() == RequestState::Open
        && request
            .change
            .as_ref()
            .is_some_and(|change| change.head_oid != change.base.review_base_oid())
}

fn validate_command(request: &Request, request_id: &str, actor: &str) -> Result<(), DomainError> {
    validate_required("request id", request_id)?;
    validate_required("actor user id", actor)?;
    if request.id == request_id {
        Ok(())
    } else {
        Err(DomainError::not_found("request not found"))
    }
}

fn append_event(
    request: &mut Request,
    id: String,
    actor: String,
    kind: RequestEventKind,
    payload: RequestEventPayload,
    now: u64,
) -> Result<RequestEvent, DomainError> {
    request.activity_version = request
        .activity_version
        .checked_add(1)
        .ok_or_else(|| DomainError::conflict("request activity version overflow"))?;
    Ok(RequestEvent {
        id,
        request_id: request.id.clone(),
        actor_user_id: Some(actor),
        kind,
        position: request.activity_version,
        payload,
        created_at_unix: now,
    })
}

#[cfg(test)]
mod tests;
