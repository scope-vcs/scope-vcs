use super::requests::*;
use crate::views::{ViewId, Views};
use crate::{
    error::DomainErrorKind,
    repository::access::{RepositoryAccess, RepositoryActor},
    requests::fixtures::{access, author_actor, open_request, owner_actor, start_input},
};

#[test]
fn new_request_is_an_unsubmitted_draft() {
    let mutation = start_request(
        StartRequestFacts::default(),
        start_input(RequestActorRole::Public),
        &Views::builtin(),
    )
    .unwrap();

    assert_eq!(mutation.request.state(), RequestState::Draft);
    assert!(!mutation.request.is_submitted());
    assert!(!policy_for(&mutation.request, ViewerKind::Anonymous).counts_as_open);
    assert_eq!(mutation.request.closed_at_unix(), None);
    mutation.request.validate_facts().unwrap();
}

#[test]
fn started_event_identity_is_bounded_at_maximum_request_sizes() {
    let title = "t".repeat(REQUEST_TITLE_MAX_BYTES);
    let description = "d".repeat(REQUEST_DESCRIPTION_MAX_BYTES);
    let identity = request_identity_audit_fact(&title, &description).unwrap();
    let payload = RequestEventPayload::Started {
        identity: identity.clone(),
    };

    assert_eq!(identity.title_byte_count, REQUEST_TITLE_MAX_BYTES as u64);
    assert_eq!(
        identity.description_byte_count,
        REQUEST_DESCRIPTION_MAX_BYTES as u64
    );
    assert_eq!(identity.title_sha256.len(), 64);
    assert_eq!(identity.description_sha256.len(), 64);
    assert!(serde_json::to_vec(&payload).unwrap().len() < 512);
}

#[test]
fn request_name_rules_and_repository_uniqueness_remain_domain_owned() {
    for invalid in [
        "main",
        "HEAD",
        "two words",
        "nested/name",
        "-leading",
        "UPPER",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let mut input = start_input(RequestActorRole::Public);
        input.name = invalid.to_string();
        assert!(start_request(StartRequestFacts::default(), input, &Views::builtin()).is_err());
    }

    start_request(
        StartRequestFacts::default(),
        start_input(RequestActorRole::Public),
        &Views::builtin(),
    )
    .unwrap();
    let mut duplicate = start_input(RequestActorRole::Public);
    duplicate.id = "request_2".to_string();
    assert!(
        start_request(
            StartRequestFacts {
                request_name_exists: true,
                ..Default::default()
            },
            duplicate,
            &Views::builtin()
        )
        .is_err()
    );
    assert_eq!(canonical_request_ref("fix-parser"), "refs/heads/fix-parser");
}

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
fn open_request_edits_and_revisions_stay_open() {
    let request = open_request();
    let revised = record_request_revision(
        request,
        owner_actor(),
        false,
        RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: "request_1".to_string(),
            actor_user_id: "author".to_string(),
            expected_old_head_oid: Some("head".to_string()),
            new_head_oid: "head-2".to_string(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: "event_revision".to_string(),
            body: None,
            now_unix: 22,
        },
    )
    .unwrap();

    assert_eq!(revised.request.state(), RequestState::Open);
    assert_eq!(revised.request.submitted_at_unix(), Some(20));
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
fn draft_close_deletes_and_open_close_preserves_exact_actor() {
    let draft = pushed_draft();
    let CloseRequestMutation::DeletedDraft { request, .. } =
        close_request(draft, Vec::new(), Vec::new(), close_input("author", false)).unwrap()
    else {
        panic!("draft close must delete the request");
    };
    assert_eq!(request.id, "request_1");

    let open = open_request();
    let mutation = close_request(
        open,
        Vec::new(),
        Vec::new(),
        close_input("maintainer", true),
    )
    .unwrap();
    let CloseRequestMutation::Closed { request, event } = mutation else {
        panic!("submitted request must remain as closed history");
    };
    assert_eq!(request.state(), RequestState::Closed);
    assert_eq!(request.closed_by_user_id(), Some("maintainer"));
    assert_eq!(event.actor_user_id.as_deref(), Some("maintainer"));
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

#[test]
fn completed_discussion_transitions_are_allowed_only_in_public_requests() {
    for (view, allowed) in [(ViewId::public(), true), (ViewId::private(), false)] {
        let mut request = open_request();
        request.view = view;
        let (request, open, resolved) = completed_request_discussions(request);

        let resolve = resolve_request_discussion(
            request.clone(),
            owner_actor(),
            open,
            transition_input("discussion_open", "event_completed_resolve", 31),
        );
        let reopen = reopen_request_discussion(
            request,
            owner_actor(),
            resolved,
            transition_input("discussion_resolved", "event_completed_reopen", 32),
        );
        if allowed {
            let resolved = resolve.unwrap();
            assert_eq!(resolved.request.state(), RequestState::Closed);
            assert_eq!(
                resolved.discussion.status,
                RequestDiscussionStatus::Resolved
            );
            let reopened = reopen.unwrap();
            assert_eq!(reopened.request.state(), RequestState::Closed);
            assert_eq!(reopened.discussion.status, RequestDiscussionStatus::Open);
        } else {
            assert_eq!(resolve.unwrap_err().kind, DomainErrorKind::Forbidden);
            assert_eq!(reopen.unwrap_err().kind, DomainErrorKind::Forbidden);
        }
    }
}

fn completed_request_discussions(
    request: Request,
) -> (Request, RequestDiscussion, RequestDiscussion) {
    let create = |request, id: &str| {
        create_request_discussion(
            request,
            owner_actor(),
            false,
            CreateRequestDiscussionInput {
                request_id: "request_1".to_string(),
                id: id.to_string(),
                actor_user_id: "author".to_string(),
                client_discussion_id: format!("client_{id}"),
                body_markdown: "Review this invariant".to_string(),
                anchor: None,
                now_unix: 21,
            },
        )
        .unwrap()
    };
    let open = create(request, "discussion_open");
    let to_resolve = create(open.request, "discussion_resolved");
    let resolved = resolve_request_discussion(
        to_resolve.request,
        owner_actor(),
        to_resolve.discussion,
        transition_input("discussion_resolved", "event_initial_resolve", 22),
    )
    .unwrap();
    let mut request = resolved.request;
    request = crate::requests::Request::restore(crate::requests::StoredRequest {
        lifecycle: crate::requests::RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some("maintainer".to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
    .unwrap();
    request.validate_facts().unwrap();
    (request, open.discussion, resolved.discussion)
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
fn request_creation_checks_id_then_name_then_public_working_limit() {
    let mut facts = StartRequestFacts {
        stack_depth: 1,
        request_id_exists: true,
        request_name_exists: true,
        public_working_request_count: PUBLIC_WORKING_REQUEST_LIMIT,
    };
    assert_eq!(
        start_request(
            facts,
            start_input(RequestActorRole::Public),
            &Views::builtin()
        )
        .unwrap_err()
        .message,
        "request already exists"
    );
    facts.request_id_exists = false;
    assert_eq!(
        start_request(
            facts,
            start_input(RequestActorRole::Public),
            &Views::builtin()
        )
        .unwrap_err()
        .message,
        "request name already exists"
    );
    facts.request_name_exists = false;
    assert!(
        start_request(
            facts,
            start_input(RequestActorRole::Public),
            &Views::builtin()
        )
        .unwrap_err()
        .message
        .contains("Working requests")
    );
    let mut maintainer = start_input(RequestActorRole::Public);
    maintainer.author_role = RequestActorRole::Member;
    assert!(start_request(facts, maintainer, &Views::builtin()).is_ok());
    facts.public_working_request_count -= 1;
    assert!(
        start_request(
            facts,
            start_input(RequestActorRole::Public),
            &Views::builtin()
        )
        .is_ok()
    );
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

#[test]
fn discussion_read_receipts_clamp_and_never_move_backwards() {
    let (_, discussion, _) = completed_request_discussions(open_request());
    let input = MarkRequestDiscussionReadInput {
        discussion_id: discussion.id.clone(),
        user_id: "reader".to_string(),
        through_position: u64::MAX,
        now_unix: 40,
    };
    let state = mark_request_discussion_read(&discussion, None, input.clone()).unwrap();
    assert_eq!(
        state.read_through_position,
        discussion.last_activity_position
    );
    let unchanged = mark_request_discussion_read(
        &discussion,
        Some(state.clone()),
        MarkRequestDiscussionReadInput {
            through_position: 0,
            now_unix: 41,
            ..input
        },
    )
    .unwrap();
    assert_eq!(unchanged, state);
}

fn transition_input(
    discussion_id: impl Into<String>,
    event_id: &str,
    now_unix: u64,
) -> RequestDiscussionTransitionInput {
    RequestDiscussionTransitionInput {
        request_id: "request_1".to_string(),
        discussion_id: discussion_id.into(),
        actor_user_id: "maintainer".to_string(),
        event_id: event_id.to_string(),
        now_unix,
    }
}
