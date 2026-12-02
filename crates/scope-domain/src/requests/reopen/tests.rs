use super::*;
use crate::error::DomainErrorKind;
use crate::repository::access::{RepositoryAccess, RepositoryActor};
use crate::requests::fixtures::{access, asked_request, author_actor, open_request, owner_actor};
use crate::requests::{
    PUBLIC_OPEN_ASK_LIMIT, PUBLIC_WORKING_REQUEST_LIMIT, RequestActor, RequestActorRole,
    RequestAskOrigin, RequestBase, RequestCloseReason, RequestLifecycle, RequestStackStatus,
    RequestViewer, StoredRequest, request_policy,
};
use crate::views::{ViewId, Views};

fn closed_by(request: &Request, closer: &str) -> Request {
    Request::restore(StoredRequest {
        lifecycle: RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some(closer.to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
    .unwrap()
}

fn merged(request: &Request) -> Request {
    Request::restore(StoredRequest {
        lifecycle: RequestLifecycle {
            merged_at_unix: Some(30),
            merged_by_user_id: Some("maintainer".to_string()),
            merged_head_oid: request.head_oid().map(str::to_string),
            merged_main_oid: Some("main-after".to_string()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
    .unwrap()
}

fn readable(request: &Request) -> ReopenRequestFacts {
    ReopenRequestFacts {
        event_id_exists: false,
        public_working_request_count: 0,
        public_open_ask_count: 0,
        expected_head_oid: request.head_oid().map(str::to_string),
        expected_base_version: request.change.as_ref().map(|change| change.base_version),
        head_readable: true,
        parent_pin: None,
    }
}

fn native_ask() -> Request {
    let mut ask = asked_request();
    if let Some(ask) = ask.ask.as_mut() {
        ask.origin = RequestAskOrigin::Native {
            asker_user_id: Some("asker".to_string()),
        };
    }
    ask.lifecycle.close_reason = Some(RequestCloseReason::NotPlanned);
    ask
}

fn reopen_input(actor: &str) -> ReopenRequestInput {
    ReopenRequestInput {
        request_id: "request_1".to_string(),
        actor_user_id: actor.to_string(),
        event_id: "event_reopened".to_string(),
        now_unix: 40,
    }
}

fn acting(maintainer: bool) -> RequestActor<'static> {
    if maintainer {
        owner_actor()
    } else {
        author_actor()
    }
}

#[test]
fn reopen_permission_and_mutation_agree_for_closers_and_states() {
    let open = open_request();
    let ask = native_ask();
    for (request, actor, maintainer, refusal) in [
        (closed_by(&ask, "asker"), "asker", false, None),
        (
            closed_by(&ask, "maintainer"),
            "asker",
            false,
            Some((
                DomainErrorKind::Forbidden,
                "only a repo maintainer can reopen a request a maintainer closed",
            )),
        ),
        (closed_by(&open, "author"), "author", false, None),
        (closed_by(&open, "author"), "maintainer", true, None),
        (closed_by(&open, "maintainer"), "maintainer", true, None),
        (
            closed_by(&open, "maintainer"),
            "author",
            false,
            Some((
                DomainErrorKind::Forbidden,
                "only a repo maintainer can reopen a request a maintainer closed",
            )),
        ),
        (
            closed_by(&open, "stranger"),
            "stranger",
            false,
            Some((
                DomainErrorKind::Forbidden,
                "request author, asker, or repo maintainer required",
            )),
        ),
        (
            open.clone(),
            "author",
            false,
            Some((DomainErrorKind::Conflict, "request is not closed")),
        ),
        (
            merged(&open),
            "maintainer",
            true,
            Some((DomainErrorKind::Conflict, "a merged request stays merged")),
        ),
    ] {
        let viewer_access = if maintainer {
            access(RepositoryActor::Member, ViewId::private(), true)
        } else {
            RepositoryAccess::anonymous(&crate::views::Views::builtin())
        };
        let can_reopen = request_policy(
            &request,
            RequestViewer::new(viewer_access, Some(actor), false),
            &Views::builtin(),
        )
        .permissions
        .can_reopen;
        let facts = readable(&request);
        let result = reopen_request(
            request,
            acting(maintainer),
            None,
            facts,
            reopen_input(actor),
        );
        assert_eq!(can_reopen, refusal.is_none(), "{actor} {refusal:?}");
        match refusal {
            None => assert!(result.is_ok(), "{actor}"),
            Some((kind, message)) => {
                let error = result.unwrap_err();
                assert_eq!((error.kind, error.message.as_str()), (kind, message));
            }
        }
    }
}

#[test]
fn reopen_refusals_follow_the_working_or_ask_limit_the_head_and_the_event_id() {
    let closed = closed_by(&open_request(), "author");
    let closed_ask = closed_by(&native_ask(), "asker");
    let at_limit = ReopenRequestFacts {
        public_working_request_count: PUBLIC_WORKING_REQUEST_LIMIT,
        public_open_ask_count: PUBLIC_OPEN_ASK_LIMIT,
        ..readable(&closed)
    };
    for (request, facts, actor, maintainer, refusal) in [
        (
            &closed,
            at_limit.clone(),
            "author",
            false,
            Some("Working requests"),
        ),
        (&closed, at_limit.clone(), "maintainer", true, None),
        (
            &closed,
            ReopenRequestFacts {
                public_working_request_count: PUBLIC_WORKING_REQUEST_LIMIT - 1,
                ..at_limit
            },
            "author",
            false,
            None,
        ),
        (
            &closed_ask,
            ReopenRequestFacts {
                public_open_ask_count: PUBLIC_OPEN_ASK_LIMIT,
                ..readable(&closed_ask)
            },
            "asker",
            false,
            Some("Asked requests"),
        ),
        (
            &closed_ask,
            ReopenRequestFacts {
                public_working_request_count: PUBLIC_WORKING_REQUEST_LIMIT,
                public_open_ask_count: PUBLIC_OPEN_ASK_LIMIT - 1,
                ..readable(&closed_ask)
            },
            "asker",
            false,
            None,
        ),
        (
            &closed,
            ReopenRequestFacts {
                head_readable: false,
                ..readable(&closed)
            },
            "maintainer",
            true,
            Some("start a new request"),
        ),
        (
            &closed,
            ReopenRequestFacts {
                event_id_exists: true,
                ..readable(&closed)
            },
            "maintainer",
            true,
            Some("request event already exists"),
        ),
        (
            &closed,
            ReopenRequestFacts {
                expected_head_oid: Some("previous-head".to_string()),
                ..readable(&closed)
            },
            "maintainer",
            true,
            Some("request changed while reopening; retry"),
        ),
        (
            &closed,
            ReopenRequestFacts {
                expected_base_version: Some(closed.change().unwrap().base_version - 1),
                ..readable(&closed)
            },
            "maintainer",
            true,
            Some("request changed while reopening; retry"),
        ),
    ] {
        match (
            reopen_request(
                request.clone(),
                acting(maintainer),
                None,
                facts,
                reopen_input(actor),
            ),
            refusal,
        ) {
            (Ok(_), None) => {}
            (Err(error), Some(refusal)) => {
                assert_eq!(error.kind, DomainErrorKind::Conflict);
                assert!(error.message.contains(refusal), "{}", error.message);
            }
            (result, refusal) => panic!("{actor} {refusal:?}: {result:?}"),
        }
    }
}

#[test]
fn reopening_clears_the_close_and_records_the_head_it_returns_to() {
    let open = open_request();
    let mut asked = asked_request();
    asked.lifecycle.close_reason = Some(RequestCloseReason::Completed);
    asked.lifecycle.close_named_request_id = Some("request_2".to_string());
    for (closed, state) in [
        (closed_by(&open, "author"), RequestState::Open),
        (closed_by(&asked, "maintainer"), RequestState::Asked),
    ] {
        let RequestTimelineMutation { request, event } = reopen_request(
            closed.clone(),
            acting(true),
            None,
            readable(&closed),
            reopen_input("maintainer"),
        )
        .unwrap();
        assert_eq!(request.state(), state);
        assert_eq!(request.head_oid(), closed.head_oid());
        assert_eq!(request.lifecycle().closed_by_user_id, None);
        assert_eq!(request.close_reason(), None);
        assert_eq!(request.close_named_request_id(), None);
        assert_eq!(request.updated_at_unix, 40);
        assert_eq!(event.kind, RequestEventKind::Reopened);
        assert_eq!(
            event.payload,
            RequestEventPayload::Reopened {
                head_oid: closed.head_oid().map(str::to_string)
            }
        );
        assert_eq!(event.position, closed.activity_version + 1);
        assert_eq!(request.activity_version, event.position);
    }
}

fn stack() -> (Request, Request) {
    let mut parent = open_request();
    parent.id = "parent".into();
    parent.view = ViewId::private();
    parent.author_role = RequestActorRole::Owner;
    parent.change_mut().unwrap().head_oid = "a".repeat(40);
    let mut child = parent.clone();
    child.id = "request_1".into();
    let change = child.change_mut().unwrap();
    change.base = RequestBase::Request {
        request_id: parent.id.clone(),
        revision_id: "parent-revision".into(),
        head_oid: "a".repeat(40),
    };
    change.stack_depth = 2;
    change.stack_status = RequestStackStatus::ParentClosed;
    change.head_oid = "b".repeat(40);
    (parent, closed_by(&child, "maintainer"))
}

#[test]
fn a_reopened_child_restacks_on_its_parent_as_it_is_now() {
    let (open_parent, closed_child) = stack();
    let closed_parent = closed_by(&open_parent, "maintainer");
    let mut moved_parent = open_parent.clone();
    moved_parent.change_mut().unwrap().head_oid = "c".repeat(40);
    let pin = |parent: &Request, parent_contains_pin| ReopenRequestFacts {
        parent_pin: Some(ReopenParentPin {
            parent_head_oid: parent.change().unwrap().head_oid.clone(),
            parent_contains_pin,
        }),
        ..readable(&closed_child)
    };
    for (parent, facts, outcome) in [
        (
            &closed_parent,
            readable(&closed_child),
            Ok(RequestStackStatus::ParentClosed),
        ),
        (
            &open_parent,
            pin(&open_parent, true),
            Ok(RequestStackStatus::WaitingForParent),
        ),
        (
            &open_parent,
            pin(&open_parent, false),
            Ok(RequestStackStatus::ParentRewritten),
        ),
        (
            &open_parent,
            pin(&moved_parent, true),
            Err("request parent changed while reopening; retry"),
        ),
        (
            &open_parent,
            readable(&closed_child),
            Err("request parent changed while reopening; retry"),
        ),
    ] {
        let reopened = reopen_request(
            closed_child.clone(),
            acting(true),
            Some(parent),
            facts,
            reopen_input("maintainer"),
        );
        assert_eq!(
            reopened
                .map(|mutation| mutation.request.change().unwrap().stack_status)
                .map_err(|error| error.message),
            outcome.map_err(str::to_string),
            "{:?}",
            parent.head_oid()
        );
    }
}
