use super::*;

#[tokio::test]
async fn create_repo_route_creates_user_and_lists_repo() {
    let state = test_state_with_jwks();
    let response = api_request(
        router(state.clone()),
        "POST",
        "/v1/repos",
        Some(&bearer_header()),
        Some(r#"{"name":"Scope_App"}"#),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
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

    let duplicate = api_request(
        router(state.clone()),
        "POST",
        "/v1/repos",
        Some(&bearer_header()),
        Some(r#"{"name":"Scope_App"}"#),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let duplicate: scope_api_contract::ErrorResponse =
        serde_json::from_value(response_json(duplicate).await).unwrap();
    assert_eq!(duplicate.code, scope_api_contract::ErrorCode::Conflict);
    assert!(duplicate.instruction.unwrap().contains("scope init --name"));

    let response = api_request(
        router(state.clone()),
        "GET",
        "/v1/users/owner/repos",
        Some(&bearer_header()),
        None,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["handle"], "owner");
    assert_eq!(body["repositories"][0]["id"], "owner/scope_app");
}
