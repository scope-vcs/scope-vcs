use super::{ReopenRequestCommand, persist_reopen};
use crate::use_cases::request_close::{CloseRequestCommand, persist_close};
use crate::use_cases::request_test_fixtures::{public_start_input, seeded, start_public_request};
use scope_domain::requests::{PUBLIC_WORKING_REQUEST_LIMIT, RequestEventKind, RequestState};

fn reopen(actor: &str, event_id: &str) -> ReopenRequestCommand {
    ReopenRequestCommand {
        request_id: "req_1".into(),
        actor_user_id: actor.into(),
        head_readable: true,
        parent_pin: None,
        landed_parent_children: Vec::new(),
        stack_children: Vec::new(),
        event_id: event_id.into(),
        now_unix: 8,
    }
}

#[tokio::test]
async fn a_public_author_at_the_working_limit_waits_while_a_maintainer_reopens_from_storage() {
    let state = seeded(false);
    let store = &state.metadata;
    start_public_request(store).await;
    store
        .requests()
        .mutate_request_for_tests("req_1", |request| {
            request.lifecycle.submitted_at_unix = Some(4);
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();
    persist_close(
        &store.requests(),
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
    .unwrap();
    for index in 0..PUBLIC_WORKING_REQUEST_LIMIT {
        let mut draft = public_start_input();
        draft.id = format!("req_draft_{index}");
        draft.name = format!("draft-{index}");
        draft.event_id = format!("event_draft_{index}");
        store.requests().start_request(draft).await.unwrap();
    }

    let refused = persist_reopen(&store.requests(), reopen("user_public", "event_refused"))
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Working requests"),
        "{refused}"
    );
    persist_reopen(&store.requests(), reopen("user_owner", "event_reopened"))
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
