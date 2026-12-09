use super::*;
use scope_domain::requests::RequestState;

async fn authorize_layer(state: &AppState, request_id: &str) -> serde_json::Value {
    let revision = state
        .metadata
        .requests()
        .latest_request_revision(request_id)
        .await
        .unwrap()
        .unwrap();
    expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &scope_api_contract::routes::repo_request_auto_merge(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                request_id,
            ),
            Some(&bearer_header()),
            Some(
                &serde_json::json!({
                    "expected_revision_id": revision.id,
                    "expected_head_oid": revision.new_head_oid,
                })
                .to_string(),
            ),
        )
        .await,
        StatusCode::OK,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parent_authorization_never_authorizes_its_child() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    authorize_layer(state, &fixture.parent_id).await;
    assert_eq!(
        crate::use_cases::request_auto_merge::reconcile_once(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        stack_request(state, &fixture.parent_id).await.state(),
        RequestState::Merged
    );
    assert_eq!(
        stack_request(state, &fixture.child_id).await.state(),
        RequestState::Open
    );
    assert!(
        state
            .metadata
            .requests()
            .request_auto_merge_intent(&fixture.child_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        crate::use_cases::request_auto_merge::reconcile_once(state, unix_now() + 10)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        fixture.main_file("/parent.txt").await.as_deref(),
        Some("parent layer\n")
    );
    assert_eq!(fixture.main_file("/child.txt").await, None);
}
