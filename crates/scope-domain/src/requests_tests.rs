use super::requests::*;
use crate::views::{ViewId, Views};
use crate::{
    error::{DomainError, DomainErrorKind},
    repository::access::{RepositoryAccess, RepositoryActor},
    requests::fixtures::{access, author_actor, open_request, working_request},
};
use DomainErrorKind::{Conflict, Forbidden};

fn closed(request: &Request) -> Result<Request, DomainError> {
    Request::restore(StoredRequest {
        lifecycle: RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some("author".to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
}

fn merged(request: &Request, at_unix: u64) -> Result<Request, DomainError> {
    Request::restore(StoredRequest {
        lifecycle: RequestLifecycle {
            merged_at_unix: Some(at_unix),
            merged_by_user_id: Some("maintainer".to_string()),
            merged_head_oid: Some(request.change().unwrap().head_oid.clone()),
            merged_main_oid: Some("main-after".to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: at_unix,
        ..request.stored()
    })
}

#[test]
fn terminal_facts_require_submission_and_are_mutually_exclusive() {
    let request = closed(&open_request()).unwrap();
    request.validate_facts().unwrap();
    assert_eq!(request.state(), RequestState::Closed);
    assert!(merged(&request, 31).is_err());
    assert!(closed(&pushed_draft()).is_err());
}

#[test]
fn policy_keeps_drafts_private_and_open_requests_visible_and_mutable() {
    let draft = pushed_draft();
    assert!(!policy_for(&draft, ViewerKind::Anonymous).exact_visible);
    let author = policy_for(&draft, ViewerKind::Author).permissions;
    assert!(author.can_submit && author.can_push_branch && author.can_close);
    assert!(
        !policy_for(&draft, ViewerKind::Maintainer)
            .permissions
            .can_close
    );

    let open = open_request();
    assert!(policy_for(&open, ViewerKind::Anonymous).exact_visible);
    assert!(policy_for(&open, ViewerKind::Anonymous).counts_as_open);
    assert!(
        policy_for(&open, ViewerKind::Author)
            .permissions
            .can_push_branch
    );
    let maintainer = policy_for(&open, ViewerKind::Maintainer).permissions;
    assert!(maintainer.can_push_branch && maintainer.can_merge && maintainer.can_close);
}

#[test]
fn close_permission_and_mutation_agree_for_roles_and_terminal_states() {
    let draft = pushed_draft();
    let open = open_request();
    let closed = closed(&open).unwrap();
    let merged = merged(&open, 30).unwrap();
    closed.validate_facts().unwrap();
    merged.validate_facts().unwrap();
    let draft_only = "only the request author can delete a draft";
    let author_or_maintainer = "request author or repo maintainer required";

    for (request, actor, maintainer, kind, message) in [
        (draft.clone(), "maintainer", true, Forbidden, draft_only),
        (draft, "stranger", false, Forbidden, draft_only),
        (open, "stranger", false, Forbidden, author_or_maintainer),
        (
            closed.clone(),
            "author",
            false,
            Conflict,
            "request is already closed",
        ),
        (closed, "stranger", false, Forbidden, author_or_maintainer),
        (
            merged.clone(),
            "maintainer",
            true,
            Conflict,
            "request is already merged",
        ),
        (merged, "stranger", false, Forbidden, author_or_maintainer),
    ] {
        let error = close_request(
            request.clone(),
            Vec::new(),
            Vec::new(),
            close_input(actor, maintainer),
        )
        .unwrap_err();
        assert_eq!(error.kind, kind);
        assert_eq!(error.message, message);
        assert!(
            !request_policy(
                &request,
                RequestViewer::new(
                    if maintainer {
                        access(RepositoryActor::Member, ViewId::private(), true)
                    } else {
                        RepositoryAccess::anonymous(&Views::builtin())
                    },
                    Some(actor),
                    false,
                ),
                &Views::builtin(),
            )
            .permissions
            .can_close
        );
    }
}

#[derive(Clone, Copy)]
enum ViewerKind {
    Anonymous,
    Author,
    Maintainer,
}

fn policy_for(request: &Request, viewer: ViewerKind) -> RequestPolicyDecision {
    let access = match viewer {
        ViewerKind::Maintainer => access(RepositoryActor::Member, ViewId::private(), true),
        ViewerKind::Anonymous | ViewerKind::Author => {
            RepositoryAccess::anonymous(&Views::builtin())
        }
    };
    let user_id = match viewer {
        ViewerKind::Anonymous => None,
        ViewerKind::Author => request.author_user_id.as_deref(),
        ViewerKind::Maintainer => Some("maintainer"),
    };
    request_policy(
        request,
        RequestViewer::new(access, user_id, false),
        &Views::builtin(),
    )
}

fn pushed_draft() -> Request {
    crate::requests::fixtures::pushed_draft(RequestActorRole::Public)
}

fn close_input(actor: &str, actor_is_maintainer: bool) -> CloseRequestInput {
    CloseRequestInput {
        request_id: "request_1".to_string(),
        actor_user_id: actor.to_string(),
        actor_is_maintainer,
        reason: None,
        event_id: "event_closed".to_string(),
        now_unix: 30,
    }
}

#[test]
fn public_view_member_cannot_read_private_request_metadata() {
    let mut request = open_request();
    request.view = ViewId::private();
    let mut access = access(RepositoryActor::Member, ViewId::private(), true);
    access.view = Some(ViewId::public());
    let decision = request_policy(
        &request,
        RequestViewer::new(access, Some("maintainer"), false),
        &Views::builtin(),
    );
    assert!(!decision.listable);
    assert!(!decision.exact_visible);
    assert!(!decision.permissions.can_pull_branch);
    assert!(policy_for(&request, ViewerKind::Maintainer).exact_visible);
}

#[test]
fn discussion_creation_checks_access_before_id_collision() {
    let input = CreateRequestDiscussionInput {
        request_id: "request_1".to_string(),
        id: "discussion_1".to_string(),
        actor_user_id: "outsider".to_string(),
        client_discussion_id: "client_1".to_string(),
        body_markdown: "Review".to_string(),
        anchor: None,
        now_unix: 21,
    };
    assert_eq!(
        create_request_discussion(working_request(), author_actor(), true, input.clone())
            .unwrap_err()
            .kind,
        Forbidden
    );
    assert_eq!(
        create_request_discussion(
            working_request(),
            author_actor(),
            true,
            CreateRequestDiscussionInput {
                actor_user_id: "author".to_string(),
                ..input
            }
        )
        .unwrap_err()
        .message,
        "request discussion already exists"
    );
}
