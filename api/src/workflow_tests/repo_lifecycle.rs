use super::*;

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
