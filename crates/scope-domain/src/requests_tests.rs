use super::requests::*;
use crate::views::{ViewId, Views};
use crate::{
    error::DomainErrorKind,
    repository::access::{RepositoryAccess, RepositoryActor},
    requests::fixtures::{access, author_actor, open_request},
};

#[test]
fn terminal_facts_require_submission_and_are_mutually_exclusive() {
    let mut request = open_request();
    request = crate::requests::Request::restore(crate::requests::StoredRequest {
        lifecycle: crate::requests::RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some("author".to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
    .unwrap();
    request.validate_facts().unwrap();
    assert_eq!(request.state(), RequestState::Closed);

    assert!(
        crate::requests::Request::restore(crate::requests::StoredRequest {
            lifecycle: crate::requests::RequestLifecycle {
                merged_at_unix: Some(31),
                merged_by_user_id: Some("maintainer".to_string()),
                merged_head_oid: Some("head".to_string()),
                merged_main_oid: Some("main-after".to_string()),
                ..request.lifecycle().clone()
            },
            updated_at_unix: 31,
            ..request.stored()
        })
        .is_err()
    );

    let draft = pushed_draft();
    assert!(
        crate::requests::Request::restore(crate::requests::StoredRequest {
            lifecycle: crate::requests::RequestLifecycle {
                closed_at_unix: Some(30),
                closed_by_user_id: Some("author".to_string()),
                ..draft.lifecycle().clone()
            },
            updated_at_unix: 30,
            ..draft.stored()
        })
        .is_err()
    );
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
    assert!(
        policy_for(&open, ViewerKind::Maintainer)
            .permissions
            .can_push_branch
    );
    assert!(
        policy_for(&open, ViewerKind::Maintainer)
            .permissions
            .can_merge
    );
    assert!(
        policy_for(&open, ViewerKind::Maintainer)
            .permissions
            .can_close
    );
}

#[test]
fn close_permission_and_mutation_agree_for_roles_and_terminal_states() {
    let draft = pushed_draft();
    let open = open_request();
    let mut closed = open.clone();
    closed = crate::requests::Request::restore(crate::requests::StoredRequest {
        lifecycle: crate::requests::RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some("author".to_string()),
            ..closed.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..closed.stored()
    })
    .unwrap();
    let mut merged = open.clone();
    merged = crate::requests::Request::restore(crate::requests::StoredRequest {
        lifecycle: crate::requests::RequestLifecycle {
            merged_at_unix: Some(30),
            merged_by_user_id: Some("maintainer".to_string()),
            merged_head_oid: Some(merged.change().unwrap().head_oid.clone()),
            merged_main_oid: Some("main-after".to_string()),
            ..merged.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..merged.stored()
    })
    .unwrap();
    closed.validate_facts().unwrap();
    merged.validate_facts().unwrap();

    for (request, actor, maintainer, kind, message) in [
        (
            draft.clone(),
            "maintainer",
            true,
            DomainErrorKind::Forbidden,
            "only the request author can delete a draft",
        ),
        (
            draft,
            "stranger",
            false,
            DomainErrorKind::Forbidden,
            "only the request author can delete a draft",
        ),
        (
            open,
            "stranger",
            false,
            DomainErrorKind::Forbidden,
            "request author or repo maintainer required",
        ),
        (
            closed.clone(),
            "author",
            false,
            DomainErrorKind::Conflict,
            "request is already closed",
        ),
        (
            closed,
            "stranger",
            false,
            DomainErrorKind::Forbidden,
            "request author or repo maintainer required",
        ),
        (
            merged.clone(),
            "maintainer",
            true,
            DomainErrorKind::Conflict,
            "request is already merged",
        ),
        (
            merged,
            "stranger",
            false,
            DomainErrorKind::Forbidden,
            "request author or repo maintainer required",
        ),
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
                        RepositoryAccess::anonymous(&crate::views::Views::builtin())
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
            RepositoryAccess::anonymous(&crate::views::Views::builtin())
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
        create_request_discussion(
            crate::requests::fixtures::working_request(),
            author_actor(),
            true,
            input.clone()
        )
        .unwrap_err()
        .kind,
        crate::error::DomainErrorKind::Forbidden
    );
    assert_eq!(
        create_request_discussion(
            crate::requests::fixtures::working_request(),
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
