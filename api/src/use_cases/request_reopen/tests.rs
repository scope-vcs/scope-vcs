use super::{HeadGitFacts, ReopenRequestCommand, persist_reopen};
use crate::use_cases::request_close::{CloseRequestCommand, persist_close};
use crate::use_cases::request_test_fixtures::{
    public_start_input, public_upload_input, seeded, start_public_request,
};
use scope_domain::requests::{
    CloseRequestMutation, PUBLIC_WORKING_REQUEST_LIMIT, Request, RequestActorRole,
    RequestEventKind, RequestState,
};
use scope_domain::views::ViewId;
use scope_postgres::{db::RequestStore, error::PostgresErrorKind};

fn reopen(request: &Request, actor: &str, event_id: &str) -> ReopenRequestCommand {
    ReopenRequestCommand {
        request_id: request.id.clone(),
        actor_user_id: actor.into(),
        expected_head_oid: request.head_oid.clone(),
        expected_base_version: request.base_version,
        git: HeadGitFacts::unstacked(true),
        event_id: event_id.into(),
        now_unix: 8,
    }
}

async fn close_submitted_request(store: &RequestStore) -> Request {
    store
        .mutate_request_for_tests("req_1", |request| {
            request.lifecycle.submitted_at_unix = Some(4);
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();
    let CloseRequestMutation::Closed { request, .. } = persist_close(
        store,
        CloseRequestCommand {
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            reason: None,
            named_request_id: None,
            event_id: "event_closed".into(),
            now_unix: 6,
        },
    )
    .await
    .unwrap() else {
        panic!("submitted request was deleted")
    };
    request
}

#[tokio::test]
async fn a_public_author_at_the_working_limit_waits_while_a_maintainer_reopens_from_storage() {
    let state = seeded(false);
    let store = &state.metadata;
    start_public_request(store).await;
    let request = close_submitted_request(&store.requests()).await;
    for index in 0..PUBLIC_WORKING_REQUEST_LIMIT {
        let mut draft = public_start_input();
        draft.id = format!("req_draft_{index}");
        draft.name = format!("draft-{index}");
        draft.event_id = format!("event_draft_{index}");
        store.requests().start_request(draft).await.unwrap();
    }

    let refused = persist_reopen(
        &store.requests(),
        reopen(&request, "user_public", "event_refused"),
    )
    .await
    .unwrap_err();
    assert!(
        refused.to_string().contains("Working requests"),
        "{refused}"
    );
    persist_reopen(
        &store.requests(),
        reopen(&request, "user_owner", "event_reopened"),
    )
    .await
    .unwrap();

    let stored = store
        .requests()
        .request_by_id("req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state(), RequestState::Open);
    assert_eq!(stored.closed_at_unix(), None);
    assert_eq!(stored.closed_by_user_id(), None);
    let events = store
        .requests()
        .request_events_by_request_id("req_1")
        .await
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.id == "event_reopened" && event.kind == RequestEventKind::Reopened)
    );
    assert!(!events.iter().any(|event| event.id == "event_refused"));
}

#[tokio::test]
async fn reopen_rechecks_visibility_after_the_closing_author_loses_membership() {
    let state = seeded(true);
    let store = state.metadata.requests();
    store
        .start_request(scope_domain::requests::StartRequestInput {
            author_role: RequestActorRole::Member,
            author_view: ViewId::private(),
            view: ViewId::private(),
            ..public_start_input()
        })
        .await
        .unwrap();
    store
        .record_working_request_upload(public_upload_input())
        .await
        .unwrap();
    let closed = close_submitted_request(&store).await;
    let command = reopen(&closed, "user_public", "event_reopened");
    state
        .metadata
        .repositories()
        .remove_repository_member("owner", "repo", "user_owner", "user_public", 7)
        .await
        .unwrap();

    let error = persist_reopen(&store, command).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::NotFound);
    assert_eq!(
        store
            .request_by_id(&closed.id)
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Closed,
    );
}
