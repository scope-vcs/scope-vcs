use super::{
    NamedRequest, PUBLIC_WORKING_REQUEST_LIMIT, REQUEST_DESCRIPTION_MAX_BYTES,
    REQUEST_TITLE_MAX_BYTES, Request, RequestActor, RequestActorRole, RequestChange,
    RequestCloseReason, RequestEvent, RequestEventKind, RequestEventPayload, RequestRevision,
    RequestState, RequestTimelineMutation, advance_request_activity, ask::reserved_request_name,
    ensure_event_id_available, ensure_request_matches, request_identity_audit_fact,
    validate_body_size, validate_required,
};
use crate::error::DomainError;
use crate::views::{ViewId, Views};

#[derive(Clone, Copy, Debug)]
pub struct StartRequestFacts {
    pub request_id_exists: bool,
    pub request_name_exists: bool,
    pub public_working_request_count: usize,
    pub stack_depth: u32,
}

impl Default for StartRequestFacts {
    fn default() -> Self {
        Self {
            request_id_exists: false,
            request_name_exists: false,
            public_working_request_count: 0,
            stack_depth: 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StartRequestInput {
    pub id: String,
    pub repo_id: String,
    pub name: String,
    pub author_user_id: String,
    pub title: Option<String>,
    pub description_markdown: Option<String>,
    pub author_role: RequestActorRole,
    pub author_view: ViewId,
    pub view: ViewId,
    pub base: super::RequestBase,
    pub main_ancestor_oid: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RecordWorkingRequestUploadInput {
    pub request_id: String,
    pub actor_user_id: String,
    pub expected_old_head_oid: Option<String>,
    pub new_head_oid: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkingRequestUploadMutation {
    pub request: Request,
}

#[derive(Clone, Debug)]
pub struct RecordRequestRevisionInput {
    pub new_base: Option<super::RequestBase>,
    pub new_base_stack_depth: Option<u32>,
    pub request_id: String,
    pub actor_user_id: String,
    pub expected_old_head_oid: Option<String>,
    pub new_head_oid: String,
    pub git_facts: RequestRevisionGitFacts,
    pub event_id: String,
    pub body: Option<String>,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRevisionGitFacts {
    pub contains_old_head: bool,
    pub contained_main_oid: Option<String>,
    pub contained_main_descends_from_base: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRevisionMutation {
    pub request: Request,
    pub event: RequestEvent,
    pub revision: RequestRevision,
    pub stopped_auto_merges: Vec<super::StoppedAutoMergeIntent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestCloseAs {
    Completed { fixed_by: Option<NamedRequest> },
    NotPlanned,
    Duplicate { of: NamedRequest },
}

impl RequestCloseAs {
    pub fn new(
        reason: Option<RequestCloseReason>,
        named: Option<NamedRequest>,
    ) -> Result<Option<Self>, DomainError> {
        match (reason, named) {
            (Some(RequestCloseReason::Completed), fixed_by) => {
                Ok(Some(Self::Completed { fixed_by }))
            }
            (Some(RequestCloseReason::Duplicate), Some(of)) => Ok(Some(Self::Duplicate { of })),
            (Some(RequestCloseReason::NotPlanned), None) => Ok(Some(Self::NotPlanned)),
            (None, None) => Ok(None),
            (Some(RequestCloseReason::Duplicate), None) => Err(DomainError::invalid_input(
                "closing as a duplicate needs the request it duplicates",
            )),
            (Some(RequestCloseReason::NotPlanned) | None, Some(_)) => {
                Err(DomainError::invalid_input(
                    "only closing as completed or duplicate names another request",
                ))
            }
        }
    }

    fn recorded(
        self,
        request: &Request,
    ) -> Result<(RequestCloseReason, Option<String>), DomainError> {
        let named = |named: NamedRequest, itself| {
            named
                .named_by(request, itself)
                .map(|request_id| Some(request_id.to_string()))
        };
        Ok(match self {
            Self::Completed { fixed_by: None } => (RequestCloseReason::Completed, None),
            Self::Completed {
                fixed_by: Some(fixed_by),
            } => (
                RequestCloseReason::Completed,
                named(fixed_by, "a request cannot be fixed by itself")?,
            ),
            Self::NotPlanned => (RequestCloseReason::NotPlanned, None),
            Self::Duplicate { of } => (
                RequestCloseReason::Duplicate,
                named(of, "a request cannot be a duplicate of itself")?,
            ),
        })
    }
}

#[derive(Clone, Debug)]
pub struct CloseRequestInput {
    pub request_id: String,
    pub actor_user_id: String,
    pub actor_is_maintainer: bool,
    pub reason: Option<RequestCloseAs>,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseRequestMutation {
    DeletedDraft {
        request: Request,
        events: Vec<RequestEvent>,
        revisions: Vec<RequestRevision>,
    },
    Closed {
        request: Request,
        event: RequestEvent,
    },
}

pub fn start_request(
    facts: StartRequestFacts,
    input: StartRequestInput,
    views: &Views,
) -> Result<RequestTimelineMutation, DomainError> {
    validate_chosen_request_name(&input.name)?;
    open_request(facts, input, views)
}

pub(super) fn open_request(
    facts: StartRequestFacts,
    input: StartRequestInput,
    views: &Views,
) -> Result<RequestTimelineMutation, DomainError> {
    validate_start_request_input(&input, views)?;
    if facts.request_id_exists {
        return Err(DomainError::conflict("request already exists"));
    }
    if facts.request_name_exists {
        return Err(DomainError::conflict("request name already exists"));
    }
    if input.author_role == RequestActorRole::Public {
        ensure_below_public_working_request_limit(facts.public_working_request_count)?;
    }
    let title = input.title.unwrap_or_else(|| input.name.clone());
    let request = Request {
        id: input.id,
        repo_id: input.repo_id,
        author_user_id: Some(input.author_user_id),
        author_role: input.author_role,
        view: input.view,
        change: Some(RequestChange {
            branch_name: input.name,
            head_oid: input.base.review_base_oid().to_string(),
            stack_status: if matches!(input.base, super::RequestBase::Main { .. }) {
                super::RequestStackStatus::Main
            } else {
                super::RequestStackStatus::WaitingForParent
            },
            stack_depth: facts.stack_depth,
            base: input.base,
            base_version: 1,
            main_ancestor_oid: input.main_ancestor_oid,
            pushed_at_unix: None,
        }),
        title,
        description_markdown: input.description_markdown.unwrap_or_default(),
        ask: None,
        activity_version: 1,
        lifecycle: super::RequestLifecycle::default(),
        created_at_unix: input.now_unix,
        updated_at_unix: input.now_unix,
    };
    let actor_user_id = request.author_user_id.clone();
    started_request(request, input.event_id, actor_user_id)
}

pub(super) fn started_request(
    request: Request,
    event_id: String,
    actor_user_id: Option<String>,
) -> Result<RequestTimelineMutation, DomainError> {
    request.validate_facts()?;
    let event = RequestEvent {
        id: event_id,
        request_id: request.id.clone(),
        actor_user_id,
        kind: RequestEventKind::Started,
        position: 1,
        payload: RequestEventPayload::Started {
            identity: request_identity_audit_fact(&request.title, &request.description_markdown)?,
        },
        created_at_unix: request.created_at_unix,
    };
    Ok(RequestTimelineMutation { request, event })
}

pub fn record_working_request_upload(
    mut request: Request,
    actor: RequestActor<'_>,
    input: RecordWorkingRequestUploadInput,
) -> Result<WorkingRequestUploadMutation, DomainError> {
    validate_required("request id", &input.request_id)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("head oid", &input.new_head_oid)?;
    ensure_request_matches(&request, &input.request_id)?;
    if !actor.policy(&request, &input.actor_user_id).branch_mutable {
        return Err(DomainError::forbidden(
            "request branch edit access required",
        ));
    }
    if request.is_terminal() {
        return Err(DomainError::conflict("request is closed"));
    }
    let change = request.change_mut()?;
    validate_expected_head(change, input.expected_old_head_oid.as_deref())?;
    if matches!(change.base, super::RequestBase::Request { .. }) {
        return Err(DomainError::conflict(
            "parent-based uploads require stack publication evidence",
        ));
    }
    change.pushed_at_unix = Some(input.now_unix);
    change.head_oid = input.new_head_oid;
    request.updated_at_unix = input.now_unix;
    request.validate_facts()?;
    Ok(WorkingRequestUploadMutation { request })
}

pub fn record_request_revision(
    mut request: Request,
    actor: RequestActor<'_>,
    event_id_exists: bool,
    input: RecordRequestRevisionInput,
) -> Result<RequestRevisionMutation, DomainError> {
    validate_required("request id", &input.request_id)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("head oid", &input.new_head_oid)?;
    validate_required("event id", &input.event_id)?;
    ensure_event_id_available(event_id_exists)?;
    ensure_request_matches(&request, &input.request_id)?;
    if !actor.policy(&request, &input.actor_user_id).branch_mutable {
        return Err(DomainError::forbidden(
            "request branch edit access required",
        ));
    }
    if request.is_terminal() {
        return Err(DomainError::conflict(
            "closed requests cannot receive new revisions",
        ));
    }
    let change = request.change_mut()?;
    validate_expected_head(change, input.expected_old_head_oid.as_deref())?;
    if input.new_base.as_ref() == Some(&change.base) && input.new_head_oid == change.head_oid {
        return Err(DomainError::conflict(
            "revision context requires a changed review base",
        ));
    }
    let old_head_oid = change.head_oid.clone();
    let main_ancestor_oid =
        request_main_ancestor_after_revision(change, &input.git_facts).to_string();
    let selected_base = input.new_base.is_some();
    let (base, stack_depth) = match input.new_base {
        Some(base) => {
            let depth = super::stack::validate_request_base_selection(
                &base,
                input.new_base_stack_depth,
                &input.git_facts,
            )?;
            (base, depth)
        }
        None => {
            if input.new_base_stack_depth.is_some() {
                return Err(DomainError::conflict(
                    "stack depth requires an explicit parent selection",
                ));
            }
            let base = match &change.base {
                super::RequestBase::Main { .. } => super::RequestBase::Main {
                    review_base_oid: main_ancestor_oid.clone(),
                },
                base => base.clone(),
            };
            (base, change.stack_depth)
        }
    };
    let base_changed = base != change.base;
    if base_changed {
        change.base_version = change
            .base_version
            .checked_add(1)
            .ok_or_else(|| DomainError::conflict("request base version overflow"))?;
        change.base = base;
    }
    if selected_base
        || base_changed
        || (matches!(
            change.stack_status,
            super::RequestStackStatus::IntegrationConflict
                | super::RequestStackStatus::NeedsMainUpdate
        ) && old_head_oid != input.new_head_oid)
    {
        change.stack_status = if matches!(change.base, super::RequestBase::Main { .. }) {
            super::RequestStackStatus::Main
        } else {
            super::RequestStackStatus::WaitingForParent
        };
    }
    change.stack_depth = stack_depth;
    change.main_ancestor_oid = main_ancestor_oid;
    change.head_oid = input.new_head_oid.clone();
    change.pushed_at_unix = Some(input.now_unix);
    request.updated_at_unix = input.now_unix;
    let position = advance_request_activity(&mut request)?;
    request.validate_facts()?;
    let event = RequestEvent {
        id: input.event_id,
        request_id: request.id.clone(),
        actor_user_id: Some(input.actor_user_id),
        kind: RequestEventKind::RevisionPushed,
        position,
        payload: RequestEventPayload::RevisionPushed {
            old_head_oid: old_head_oid.clone(),
            new_head_oid: input.new_head_oid.clone(),
            note: input.body,
        },
        created_at_unix: input.now_unix,
    };
    let revision = super::revisions::revision(
        request.change()?,
        &event,
        old_head_oid,
        input.new_head_oid,
        !input.git_facts.contains_old_head,
    );
    Ok(RequestRevisionMutation {
        request,
        event,
        revision,
        stopped_auto_merges: Vec::new(),
    })
}

pub fn request_main_ancestor_after_revision<'a>(
    change: &'a RequestChange,
    facts: &'a RequestRevisionGitFacts,
) -> &'a str {
    match facts.contained_main_oid.as_deref() {
        Some(main_oid) if facts.contained_main_descends_from_base => main_oid,
        _ => &change.main_ancestor_oid,
    }
}

pub fn close_request(
    mut request: Request,
    events: Vec<RequestEvent>,
    revisions: Vec<RequestRevision>,
    input: CloseRequestInput,
) -> Result<CloseRequestMutation, DomainError> {
    validate_required("request id", &input.request_id)?;
    validate_required("actor user id", &input.actor_user_id)?;
    validate_required("event id", &input.event_id)?;
    ensure_request_matches(&request, &input.request_id)?;
    ensure_request_close_allowed(&request, &input.actor_user_id, input.actor_is_maintainer)?;
    let recorded = match (request.state(), input.reason) {
        (RequestState::Asked, None) => {
            return Err(DomainError::invalid_input(
                "closing this request needs a reason: completed, not planned, or duplicate",
            ));
        }
        (RequestState::Draft, Some(_)) => {
            return Err(DomainError::invalid_input(
                "deleting a draft takes no close reason",
            ));
        }
        (_, Some(reason)) => Some(reason.recorded(&request)?),
        (_, None) => None,
    };
    if request.state() == RequestState::Draft {
        let mut removed_events = events
            .into_iter()
            .filter(|event| event.request_id == request.id)
            .collect::<Vec<_>>();
        removed_events.sort_by(|left, right| left.id.cmp(&right.id));
        let mut removed_revisions = revisions
            .into_iter()
            .filter(|revision| revision.request_id == request.id)
            .collect::<Vec<_>>();
        removed_revisions.sort_by(|left, right| left.id.cmp(&right.id));
        return Ok(CloseRequestMutation::DeletedDraft {
            request,
            events: removed_events,
            revisions: removed_revisions,
        });
    }
    ensure_event_id_available(events.iter().any(|event| event.id == input.event_id))?;
    request.lifecycle.closed_at_unix = Some(input.now_unix);
    request.lifecycle.closed_by_user_id = Some(input.actor_user_id.clone());
    if let Some((reason, named_request_id)) = recorded {
        request.lifecycle.close_reason = Some(reason);
        request.lifecycle.close_named_request_id = named_request_id;
    }
    request.updated_at_unix = input.now_unix;
    let position = advance_request_activity(&mut request)?;
    request.validate_facts()?;
    let event = RequestEvent {
        id: input.event_id,
        request_id: request.id.clone(),
        actor_user_id: Some(input.actor_user_id),
        kind: RequestEventKind::Closed,
        position,
        payload: RequestEventPayload::Closed {
            head_oid: request.head_oid().map(str::to_string),
        },
        created_at_unix: input.now_unix,
    };
    Ok(CloseRequestMutation::Closed { request, event })
}

pub(super) fn ensure_below_public_working_request_limit(count: usize) -> Result<(), DomainError> {
    if count >= PUBLIC_WORKING_REQUEST_LIMIT {
        return Err(DomainError::conflict(format!(
            "public contributors cannot have more than {PUBLIC_WORKING_REQUEST_LIMIT} Working requests per repository"
        )));
    }
    Ok(())
}

pub(super) fn ensure_request_close_allowed(
    request: &Request,
    actor_user_id: &str,
    actor_is_maintainer: bool,
) -> Result<(), DomainError> {
    ensure_close_allowed(
        RequestCloseSubject {
            state: request.state(),
            actor_is_author: request.is_author(actor_user_id)
                || request
                    .ask
                    .as_ref()
                    .is_some_and(|ask| ask.is_asked_by(actor_user_id)),
        },
        actor_is_maintainer,
    )
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RequestCloseSubject {
    pub(super) state: RequestState,
    pub(super) actor_is_author: bool,
}

pub(super) fn ensure_close_allowed(
    subject: RequestCloseSubject,
    actor_is_maintainer: bool,
) -> Result<(), DomainError> {
    match subject.state {
        RequestState::Draft if !subject.actor_is_author => {
            return Err(DomainError::forbidden(
                "only the request author can delete a draft",
            ));
        }
        RequestState::Asked
        | RequestState::Draft
        | RequestState::Open
        | RequestState::Closed
        | RequestState::Merged
            if !subject.actor_is_author && !actor_is_maintainer =>
        {
            return Err(DomainError::forbidden(
                "request author or repo maintainer required",
            ));
        }
        RequestState::Closed => {
            return Err(DomainError::conflict("request is already closed"));
        }
        RequestState::Merged => {
            return Err(DomainError::conflict("request is already merged"));
        }
        RequestState::Asked | RequestState::Draft | RequestState::Open => {}
    }
    Ok(())
}

fn validate_start_request_input(
    input: &StartRequestInput,
    views: &Views,
) -> Result<(), DomainError> {
    validate_required("request id", &input.id)?;
    validate_required("repo id", &input.repo_id)?;
    validate_required("author user id", &input.author_user_id)?;
    validate_request_name(&input.name)?;
    if let Some(title) = &input.title {
        validate_required("title", title)?;
        validate_body_size("request title", title, REQUEST_TITLE_MAX_BYTES)?;
    }
    if let Some(description) = &input.description_markdown {
        validate_body_size(
            "request description",
            description,
            REQUEST_DESCRIPTION_MAX_BYTES,
        )?;
        if !super::attachments::request_attachment_references(description)?.is_empty() {
            return Err(DomainError::invalid_input(
                "attach files after creating the request",
            ));
        }
    }
    validate_required("base main oid", &input.main_ancestor_oid)?;
    validate_required("event id", &input.event_id)?;
    validate_start_request_view(input.author_role, &input.author_view, &input.view, views)?;
    Ok(())
}

pub fn validate_start_request_view(
    author_role: RequestActorRole,
    author_view: &ViewId,
    view: &ViewId,
    views: &Views,
) -> Result<(), DomainError> {
    if views.get(view).is_none() {
        return Err(DomainError::invalid_input(format!(
            "this repository has no {view} view"
        )));
    }
    if author_role == RequestActorRole::Public {
        return match views.anyone() {
            Some(anyone) if anyone == view => Ok(()),
            Some(anyone) => Err(DomainError::invalid_input(format!(
                "public contributors can only create requests in the {} view",
                views.display_name(anyone)
            ))),
            None => Err(DomainError::invalid_input(
                "this repository has no view public contributors can read",
            )),
        };
    }
    if !views.may_read_view(author_view, view) {
        return Err(DomainError::invalid_input(format!(
            "requests in the {} view need an author who can read it",
            views.display_name(view)
        )));
    }
    Ok(())
}

fn validate_expected_head(
    change: &RequestChange,
    expected: Option<&str>,
) -> Result<(), DomainError> {
    match expected {
        Some(expected) if change.head_oid != expected => Err(DomainError::conflict(
            "request branch changed since push started; fetch and retry",
        )),
        None if change.is_pushed() => Err(DomainError::conflict(
            "request branch changed since push started; fetch and retry",
        )),
        _ => Ok(()),
    }
}

pub fn validate_request_name(name: &str) -> Result<(), DomainError> {
    validate_required("request name", name)?;
    if name.len() > 48
        || !name.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || (index > 0 && byte == b'-')
        })
    {
        return Err(DomainError::invalid_input(
            "request name must match [a-z0-9][a-z0-9-]{0,47}",
        ));
    }
    if matches!(name, "main" | "head" | "scope") {
        return Err(DomainError::invalid_input("request name is reserved"));
    }
    Ok(())
}

pub fn validate_chosen_request_name(name: &str) -> Result<(), DomainError> {
    validate_request_name(name)?;
    if reserved_request_name(name) {
        return Err(DomainError::invalid_input("request name is reserved"));
    }
    Ok(())
}
