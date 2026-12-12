use super::*;
use scope_api_contract::routes::repo_request_checks_approve;

fn approve_route(request_id: &str) -> String {
    repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, request_id)
}

fn merge_route(request_id: &str) -> String {
    repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, request_id)
}

fn reviewed_head_body(request: &OwnerRequest) -> String {
    serde_json::json!({ "expected_head_oid": request.head() }).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_awaiting_approval_wait_for_a_maintainer_and_gate_the_merge() {
    let request = contributor_request(&[REQUIRED_CHECK]).await;
    let state = request.state.clone();
    let app = router(state.clone());
    let (public, member) = (contributor(), reader());
    let request_id = request.request_id.as_str();

    let waiting = checks(&state, request_id, &member).await;
    assert_eq!(waiting["state"], "awaiting-approval");
    assert_eq!(waiting["can_approve"], true);
    assert_eq!(waiting["checks"].as_array().unwrap().len(), 1);
    assert_eq!(waiting["checks"][0]["name"], REQUIRED_CHECK);
    assert_eq!(waiting["checks"][0]["status"], serde_json::Value::Null);
    assert_eq!(waiting["mergeability"]["status"], "ChecksAwaitingApproval");

    let contributor_view = checks(&state, request_id, &public).await;
    assert_eq!(contributor_view["state"], "awaiting-approval");
    assert_eq!(contributor_view["can_approve"], false);

    let (approve, body) = (approve_route(request_id), reviewed_head_body(&request));
    let refused = app.post(&approve, &public, &body);
    refused.expect_status(StatusCode::FORBIDDEN).await;
    assert_eq!(push_pass(&state, unix_now()).await, 0);

    let unapproved_merge = app.post(merge_route(request_id), &member, None);
    assert_eq!(
        unapproved_merge.expect(StatusCode::CONFLICT).await["message"],
        "CI is waiting for a maintainer to start it"
    );

    let approved = app.post(&approve, &member, &body).ok().await;
    assert_eq!(approved["state"], "started");
    assert_eq!(approved["can_approve"], false);
    assert_eq!(approved["mergeability"]["status"], "ChecksPending");
    assert_eq!(push_pass(&state, unix_now()).await, 1);

    let pending_merge = app.post(merge_route(request_id), &member, None);
    assert_eq!(
        pending_merge.expect(StatusCode::CONFLICT).await["message"],
        "CI has not finished"
    );
}
