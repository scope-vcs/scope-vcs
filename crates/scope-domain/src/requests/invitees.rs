use super::{Request, RequestActor, RequestInvitee, validate_required};
use crate::error::DomainError;
use crate::views::Views;

pub const REQUEST_ACTIVE_INVITEE_LIMIT: usize = 30;

#[derive(Clone, Debug)]
pub struct AddRequestInviteeInput {
    pub actor_user_id: String,
    pub target_user_id: String,
    pub target_is_maintainer: bool,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RemoveRequestInviteeInput {
    pub actor_user_id: String,
    pub target_user_id: String,
}

#[derive(Clone, Debug)]
pub struct LeaveRequestInput {
    pub actor_user_id: String,
}

pub fn add_request_invitee(
    request: &Request,
    target_is_invitee: bool,
    active_invitee_count: usize,
    input: AddRequestInviteeInput,
    actor: RequestActor<'_>,
) -> Result<RequestInvitee, DomainError> {
    validate_invitee_request(request, actor.views)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("invitee user id", &input.target_user_id)?;
    if !actor
        .permissions(request, &input.actor_user_id)
        .can_manage_invitees
    {
        return Err(DomainError::forbidden(
            "request invite management access required",
        ));
    }
    if request.is_author(&input.target_user_id) {
        return Err(DomainError::conflict("request author cannot be an invitee"));
    }
    if input.target_is_maintainer {
        return Err(DomainError::conflict(
            "repo maintainers do not need request invitations",
        ));
    }
    if target_is_invitee {
        return Err(DomainError::conflict(
            "user is already invited to this request",
        ));
    }
    if active_invitee_count >= REQUEST_ACTIVE_INVITEE_LIMIT {
        return Err(DomainError::conflict(format!(
            "request cannot have more than {REQUEST_ACTIVE_INVITEE_LIMIT} active invitees"
        )));
    }
    let invitee = RequestInvitee {
        request_id: request.id.clone(),
        user_id: input.target_user_id,
        invited_by_user_id: Some(input.actor_user_id),
        created_at_unix: input.now_unix,
    };
    Ok(invitee)
}

pub fn remove_request_invitee(
    request: &Request,
    invitee: Option<RequestInvitee>,
    input: RemoveRequestInviteeInput,
    actor: RequestActor<'_>,
) -> Result<RequestInvitee, DomainError> {
    validate_invitee_request(request, actor.views)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("invitee user id", &input.target_user_id)?;
    if !actor
        .permissions(request, &input.actor_user_id)
        .can_manage_invitees
    {
        return Err(DomainError::forbidden(
            "request invite management access required",
        ));
    }
    invitee
        .filter(|invitee| {
            invitee.request_id == request.id && invitee.user_id == input.target_user_id
        })
        .ok_or_else(|| DomainError::not_found("request invitee not found"))
}

pub fn leave_request(
    request: &Request,
    invitee: Option<RequestInvitee>,
    input: LeaveRequestInput,
    actor: RequestActor<'_>,
) -> Result<RequestInvitee, DomainError> {
    validate_invitee_request(request, actor.views)?;
    validate_required("actor user id", &input.actor_user_id)?;
    if !actor
        .permissions(request, &input.actor_user_id)
        .can_leave_request
    {
        return Err(DomainError::forbidden("request leave access required"));
    }
    invitee
        .filter(|invitee| {
            invitee.request_id == request.id && invitee.user_id == input.actor_user_id
        })
        .ok_or_else(|| DomainError::not_found("request invitee not found"))
}

fn validate_invitee_request(request: &Request, views: &Views) -> Result<(), DomainError> {
    match views.anyone() {
        Some(anyone) if anyone == &request.view => {}
        Some(anyone) => {
            return Err(DomainError::conflict(format!(
                "only requests in the {} view support invitees",
                views.display_name(anyone)
            )));
        }
        None => {
            return Err(DomainError::conflict(
                "only requests in a view anyone can read support invitees",
            ));
        }
    }
    if request.is_terminal() {
        return Err(DomainError::conflict("request is closed"));
    }
    Ok(())
}
