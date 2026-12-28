use super::*;
use crate::workflow_tests::native_vcs::requests::request_uri;
use scope_domain::requests::RequestState;
use serde_json::json;

async fn authorize_layer(state: &AppState, request_id: &str) -> serde_json::Value {
    let revision = state
        .metadata
        .requests()
        .latest_request_revision(request_id)
        .await
        .unwrap()
        .unwrap();
    state
        .post(
            scope_api_contract::routes::repo_request_auto_merge(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                request_id,
            ),
            &bearer_header(),
            json!({
                "expected_revision_id": revision.id,
                "expected_head_oid": revision.new_head_oid,
            }),
        )
        .ok()
        .await
}

#[tokio::test]
async fn alternatives_follow_the_extended_parent_without_moving_the_original() {
    let fixture = NativeStackFixture::create().await;
    let latest = fixture.extend_parent().await;
    let id = fixture
        .native
        .start_with(
            &bearer_header(),
            json!({
                "view": "private", "name": "another-child", "alternative_to": fixture.child_id
            }),
        )
        .await;
    let base = async |id: &str| {
        let request = fixture
            .state
            .metadata
            .requests()
            .request_by_id(id)
            .await
            .unwrap()
            .unwrap();
        request.change().unwrap().base.clone()
    };
    let alternative = base(&id).await;
    assert_eq!(
        alternative.parent_request_id(),
        Some(fixture.parent_id.as_str())
    );
    assert_eq!(alternative.review_base_oid(), latest);
    assert_eq!(
        base(&fixture.child_id).await.review_base_oid(),
        fixture.parent_pin
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submitted_alternatives_stop_auto_merge_and_losing_stacks_remain_blocked() {
    let fixture = NativeStackFixture::create().await;
    let native = &fixture.native;
    let owner = bearer_header();
    let parent = &fixture.parent_id;
    let route = request_uri(parent, "/auto-merge");
    let read = || native.app.get(&route, &owner).ok();
    let active = authorize_layer(&fixture.state, parent).await;
    let other = native
        .start_with(
            &owner,
            json!({"view": "private", "name": "replacement", "alternative_to": parent}),
        )
        .await;
    let revision = fixture
        .revise(&other, &[("/alternative.txt", b"other")])
        .await;
    assert_eq!(read().await["intent"]["status"], "Active");
    native.submit(&owner, &other).await;
    let stopped = read().await;
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["can_enable"], false);
    native
        .app
        .post(
            &route,
            &owner,
            json!({
                "expected_head_oid": fixture.parent_pin,
                "expected_revision_id": active["intent"]["revision_id"],
            }),
        )
        .expect_status(StatusCode::CONFLICT)
        .await;

    native
        .app
        .post(
            request_uri(&other, "/merge"),
            &owner,
            json!({
                "expected_head_oid": revision.head_oid,
                "expected_alternative_revision_ids": [active["intent"]["revision_id"]],
            }),
        )
        .ok()
        .await;
    let child = native
        .app
        .get(request_uri(&fixture.child_id, ""), &owner)
        .ok()
        .await;
    assert_eq!(child["request"]["change"]["stack_status"], "parent_closed");
    assert_eq!(child["request"]["state"], "Open");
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
