use super::repo_event_replay::StatementCounter;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

#[tokio::test]
async fn a_visitor_lists_repositories_in_the_same_number_of_statements_however_many_there_are() {
    let state = test_state_with_jwks();
    let mut costs = Vec::new();
    for name in ["one", "two", "three"] {
        let body = serde_json::json!({ "name": name });
        state.post("/v1/repos", &bearer_header(), body).ok().await;
        state
            .metadata
            .repositories()
            .mutate_repository_for_tests(&format!("owner/{name}"), |repo| {
                repo.record.lifecycle_state = RepoLifecycleState::Ready;
            })
            .await
            .unwrap();
        let statements = Arc::new(AtomicUsize::new(0));
        let counting =
            tracing_subscriber::registry().with(StatementCounter(Arc::clone(&statements)));
        state
            .get("/v1/users/owner/repos", None::<&str>)
            .ok()
            .with_subscriber(counting)
            .await;
        costs.push(statements.load(Ordering::Relaxed));
    }
    assert!(costs[0] > 0);
    assert_eq!(costs, [costs[0]; 3]);
}

#[tokio::test]
async fn create_repo_route_creates_user_and_lists_repo() {
    let state = test_state_with_jwks();
    let create = || state.post("/v1/repos", &bearer_header(), r#"{"name":"Scope_App"}"#);
    let body = create().ok().await;
    assert_eq!(body["repo"]["id"], "owner/scope_app");
    assert_eq!(body["repo"]["access"]["actor"], "Owner");
    assert_eq!(
        body["repo"]["git_remote_url"],
        "http://localhost:8080/git/private/owner/scope_app"
    );
    assert_eq!(
        body["init"]["git_remote_url"],
        "http://localhost:8080/git/private/owner/scope_app"
    );
    assert!(body["init"].get("token").is_none());
    assert!(body["init"].get("push_token").is_none());

    let duplicate = create()
        .expect_as::<scope_api_contract::ErrorResponse>(StatusCode::CONFLICT)
        .await;
    assert_eq!(duplicate.code, scope_api_contract::ErrorCode::Conflict);
    assert!(duplicate.instruction.unwrap().contains("scope init --name"));

    let body = state
        .get("/v1/users/owner/repos", &bearer_header())
        .ok()
        .await;
    assert_eq!(body["handle"], "owner");
    assert_eq!(body["repositories"][0]["id"], "owner/scope_app");
}
