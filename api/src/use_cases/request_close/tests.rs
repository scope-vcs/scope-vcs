use crate::use_cases::request_test_fixtures::{
    close_submitted_request, seeded, start_public_request,
};
use scope_domain::requests::RequestState;

#[tokio::test]
async fn a_maintainer_closing_an_open_request_is_recorded_as_its_closer() {
    let state = seeded(false);
    let store = &state.metadata;
    start_public_request(store).await;

    close_submitted_request(&store.requests(), "user_owner").await;

    let stored = store
        .requests()
        .request_by_id("req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state(), RequestState::Closed);
    assert_eq!(stored.closed_at_unix(), Some(6));
    assert_eq!(stored.closed_by_user_id(), Some("user_owner"));
    assert!(
        store
            .requests()
            .request_events_by_request_id("req_1")
            .await
            .unwrap()
            .iter()
            .any(|event| event.id == "event_closed")
    );
}
