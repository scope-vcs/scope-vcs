use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_reopened_after_its_parent_waits_on_the_parent_as_it_is_then() {
    let fixture = NativeStackFixture::create().await;
    let child_status = || async {
        stack_request(&fixture.state, &fixture.child_id)
            .await
            .change()
            .unwrap()
            .stack_status
    };
    close_request(&fixture.state, &fixture.parent_id).await;
    close_request(&fixture.state, &fixture.child_id).await;
    reopen_request(&fixture.state, &fixture.child_id).await;
    assert_eq!(child_status().await, RequestStackStatus::ParentClosed);
    close_request(&fixture.state, &fixture.child_id).await;
    reopen_request(&fixture.state, &fixture.parent_id).await;
    reopen_request(&fixture.state, &fixture.child_id).await;
    assert_eq!(child_status().await, RequestStackStatus::WaitingForParent);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_reopened_after_its_parent_landed_moves_onto_main() {
    let fixture = NativeStackFixture::create().await;
    let prior_evaluation = fixture
        .state
        .metadata
        .requests()
        .request_check_evaluation(&fixture.child_id, &fixture.child_head)
        .await
        .unwrap()
        .unwrap();
    close_request(&fixture.state, &fixture.child_id).await;
    let parent_head = stack_request(&fixture.state, &fixture.parent_id)
        .await
        .change()
        .unwrap()
        .head_oid
        .clone();
    let landed = merge_stack_request(&fixture.state, &fixture.parent_id, &parent_head).await;
    assert_eq!(landed.status(), StatusCode::OK);
    let reopened = reopen_request(&fixture.state, &fixture.child_id).await;
    let child = stack_request(&fixture.state, &fixture.child_id).await;
    let change = child.change().unwrap();
    assert!(
        matches!(
            change.base,
            scope_domain::requests::RequestBase::Main { .. }
        ),
        "{:?}",
        change.base
    );
    assert_eq!(
        (change.stack_depth, change.stack_status),
        (1, RequestStackStatus::Main)
    );
    assert_eq!(
        (
            &reopened["request"]["change"]["base"]["kind"],
            &reopened["request"]["change"]["base"]["review_base_oid"],
            &reopened["request"]["change"]["stack_status"],
            &reopened["request"]["change"]["base_version"],
        ),
        (
            &serde_json::json!("main"),
            &serde_json::json!(change.base.review_base_oid()),
            &serde_json::json!("main"),
            &serde_json::json!(change.base_version),
        )
    );
    let evaluation = fixture
        .state
        .metadata
        .requests()
        .request_check_evaluation(&child.id, &change.head_oid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(evaluation.id, prior_evaluation.id);
    assert!(evaluation.matches_request(&child));
}

async fn close_request(state: &AppState, request_id: &str) {
    let response = api_request(
        router(state.clone()),
        "DELETE",
        &format!("/v1/repos/owner/repo/requests/{request_id}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn reopen_request(state: &AppState, request_id: &str) -> serde_json::Value {
    let response = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/owner/repo/requests/{request_id}/reopen"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}
