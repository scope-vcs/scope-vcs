use super::*;
use crate::use_cases::request_test_fixtures::{
    public_start_input, public_upload_input, seeded, start_public_request,
};
use scope_domain::{
    requests::{RequestActorRole, RequestDiscussionReadState, RequestDiscussionStatus},
    views::ViewId,
};
use scope_postgres::{db::MetadataStore, error::PostgresErrorKind};

fn root(id: &str, now_unix: u64) -> CreateRequestDiscussionInput {
    CreateRequestDiscussionInput {
        request_id: "req_1".into(),
        id: id.into(),
        actor_user_id: "user_public".into(),
        client_discussion_id: "client_root".into(),
        body_markdown: "Parser ownership".into(),
        anchor: None,
        now_unix,
    }
}

fn reply_to(
    discussion_id: &str,
    (id, actor): (&str, &str),
    now_unix: u64,
) -> CreateRequestDiscussionReplyCommand {
    CreateRequestDiscussionReplyCommand {
        request_id: "req_1".into(),
        discussion_id: discussion_id.into(),
        id: id.into(),
        actor_user_id: actor.into(),
        client_reply_id: format!("client_{id}"),
        body_markdown: "Reply".into(),
        reply_to_reply_id: None,
        wait_after_reply: false,
        now_unix,
    }
}

#[tokio::test]
async fn discussion_transactions_are_idempotent_atomic_and_self_read() {
    let state = seeded(false);
    let requests = state.metadata.requests();
    start_public_request(&state.metadata).await;

    let first = persist_discussion(&requests, root("discussion_1", 10)).await;
    let first = first.unwrap();
    assert!(first.created);
    let discussion_id = first.discussion.id.as_str();
    let submitted = requests.mutate_request_for_tests("req_1", |request| {
        request.lifecycle.submitted_at_unix = Some(11);
        request.updated_at_unix = 11;
    });
    submitted.await.unwrap();
    let maintainer = reply_to(discussion_id, ("reply_before_retry", "user_owner"), 11);
    persist_reply(&requests, maintainer, None).await.unwrap();
    let retried = persist_discussion(&requests, root("discussion_retry_id", 12)).await;
    let retried = retried.unwrap();
    assert!(!retried.created);
    assert_eq!(retried.discussion.id, first.discussion.id);
    assert_eq!(
        retried.read_state.read_through_position,
        first.discussion.opened_position
    );
    let unread = requests.request_discussion("req_1", discussion_id, Some("user_public"));
    assert_eq!(unread.await.unwrap().unwrap().0.unread_count, 1);

    let (resolved, _) = persist_discussion_transition(
        &requests,
        TransitionRequestDiscussionCommand {
            request_id: "req_1".to_string(),
            discussion_id: discussion_id.to_string(),
            actor_user_id: "user_public".to_string(),
            event_id: "event_discussion_resolved".to_string(),
            now_unix: 13,
            transition: DiscussionTransition::Resolve,
        },
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, RequestDiscussionStatus::Resolved);
    let reopen = Some("event_discussion_reopened".to_string());
    let reply = reply_to(discussion_id, ("reply_1", "user_public"), 15);
    let reopened = persist_reply(&requests, reply, reopen).await.unwrap();
    assert_eq!(reopened.discussion.status, RequestDiscussionStatus::Open);
    assert_eq!(
        reopened.activity_event.as_ref().unwrap().position,
        reopened.reply.position
    );
}

#[tokio::test]
async fn discussion_commands_derive_actor_permissions_from_persisted_private_request() {
    let state = seeded(false);
    let store = &state.metadata;
    let mut start = public_start_input();
    start.author_user_id = "user_owner".into();
    start.author_role = RequestActorRole::Owner;
    start.view = ViewId::parse("private").unwrap();
    store.requests().start_request(start).await.unwrap();
    let mut upload = public_upload_input();
    upload.actor_user_id = "user_owner".into();
    store
        .requests()
        .record_working_request_upload(upload)
        .await
        .unwrap();

    let create = CreateRequestDiscussionInput {
        request_id: "req_1".into(),
        id: "discussion_policy".into(),
        actor_user_id: "user_public".into(),
        client_discussion_id: "client_policy".into(),
        body_markdown: "Review policy".into(),
        anchor: None,
        now_unix: 4,
    };
    assert_eq!(
        persist_discussion(&store.requests(), create.clone())
            .await
            .unwrap_err()
            .kind,
        PostgresErrorKind::PermissionDenied
    );
    let created = persist_discussion(
        &store.requests(),
        CreateRequestDiscussionInput {
            actor_user_id: "user_owner".into(),
            ..create
        },
    )
    .await
    .unwrap();
    assert_eq!(created.discussion.author.user_id(), Some("user_owner"));
    let reply = CreateRequestDiscussionReplyCommand {
        request_id: "req_1".into(),
        discussion_id: created.discussion.id.clone(),
        id: "reply_policy".into(),
        actor_user_id: "user_public".into(),
        client_reply_id: "client_reply_policy".into(),
        body_markdown: "Reply".into(),
        reply_to_reply_id: None,
        wait_after_reply: false,
        now_unix: 5,
    };
    assert_eq!(
        persist_reply(&store.requests(), reply.clone(), None)
            .await
            .unwrap_err()
            .kind,
        PostgresErrorKind::PermissionDenied
    );
    persist_reply(
        &store.requests(),
        CreateRequestDiscussionReplyCommand {
            actor_user_id: "user_owner".into(),
            ..reply
        },
        None,
    )
    .await
    .unwrap();

    for (transition, status, now_unix) in [
        (
            DiscussionTransition::Resolve,
            RequestDiscussionStatus::Resolved,
            6,
        ),
        (
            DiscussionTransition::Reopen,
            RequestDiscussionStatus::Open,
            7,
        ),
    ] {
        let command = TransitionRequestDiscussionCommand {
            request_id: "req_1".into(),
            discussion_id: created.discussion.id.clone(),
            actor_user_id: "user_public".into(),
            event_id: format!("policy_event_{now_unix}"),
            now_unix,
            transition,
        };
        assert_eq!(
            persist_discussion_transition(&store.requests(), command.clone())
                .await
                .unwrap_err()
                .kind,
            PostgresErrorKind::NotFound
        );
        let (discussion, _) = persist_discussion_transition(
            &store.requests(),
            TransitionRequestDiscussionCommand {
                actor_user_id: "user_owner".into(),
                ..command
            },
        )
        .await
        .unwrap();
        assert_eq!(discussion.status, status);
    }
    let events = store
        .requests()
        .request_events_by_request_id("req_1")
        .await
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.id.starts_with("policy_event_"))
            .count(),
        2
    );
}

async fn create_discussion_and_reply(
    store: &MetadataStore,
    actor: &str,
    now: u64,
) -> (
    CreateRequestDiscussionInput,
    CreateRequestDiscussionReplyCommand,
    RequestDiscussionReadState,
) {
    let discussion = CreateRequestDiscussionInput {
        request_id: "req_1".into(),
        id: "discussion".into(),
        actor_user_id: actor.into(),
        client_discussion_id: "client_discussion".into(),
        body_markdown: "Discussion".into(),
        anchor: None,
        now_unix: now,
    };
    persist_discussion(&store.requests(), discussion.clone())
        .await
        .unwrap();
    let reply = CreateRequestDiscussionReplyCommand {
        request_id: "req_1".into(),
        discussion_id: discussion.id.clone(),
        id: "reply".into(),
        actor_user_id: actor.into(),
        client_reply_id: "client_reply".into(),
        body_markdown: "Reply".into(),
        reply_to_reply_id: None,
        wait_after_reply: false,
        now_unix: now + 1,
    };
    let saved = persist_reply(&store.requests(), reply.clone(), None)
        .await
        .unwrap();
    (discussion, reply, saved.read_state)
}

mod revocation;
