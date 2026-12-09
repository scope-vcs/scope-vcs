use super::*;
use scope_domain::requests::{RequestAutoMergeIntentStatus, RequestState};

async fn auto_merge_response(state: &AppState, request_id: &str) -> serde_json::Value {
    expect_json(
        api_request(
            router(state.clone()),
            "GET",
            &scope_api_contract::routes::repo_request_auto_merge(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                request_id,
            ),
            Some(&bearer_header()),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await
}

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
async fn independent_authorizations_wait_then_land_three_layers_with_a_parent_extension() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    let child = stack_request(state, &fixture.child_id).await;
    let child_revision = fixture.latest_child_revision().await;
    let grandchild_id = start_private_request(
        state,
        "stack-grandchild",
        Some(serde_json::json!({
            "kind": "request",
            "request_id": child.id,
            "revision_id": child_revision.id,
            "head_oid": child.change().unwrap().head_oid,
        })),
    )
    .await;
    fixture
        .revise(
            &grandchild_id,
            &[("/grandchild.txt", b"grandchild layer\n")],
        )
        .await;
    submit_private_request(state, &grandchild_id).await;
    let grandchild_revision = state
        .metadata
        .requests()
        .latest_request_revision(&grandchild_id)
        .await
        .unwrap()
        .unwrap();
    let mut authorizations = Vec::new();
    for request_id in [&fixture.child_id, &grandchild_id] {
        let ready = auto_merge_response(state, request_id).await;
        assert_eq!(ready["can_enable"], true);
        let enabled = authorize_layer(state, request_id).await;
        assert_eq!(enabled["intent"]["status"], "Active");
        assert_eq!(
            enabled["waiting_reason"],
            "Waiting for the parent request to land"
        );
        authorizations.push(enabled["intent"]["id"].as_str().unwrap().to_string());
    }
    let child_checks = state
        .metadata
        .requests()
        .request_check_evaluation(&fixture.child_id, &fixture.child_head)
        .await
        .unwrap()
        .unwrap();
    let now = unix_now();
    assert_eq!(
        crate::use_cases::request_auto_merge::reconcile_once(state, now)
            .await
            .unwrap(),
        2
    );
    let layers = [&fixture.parent_id, &fixture.child_id, &grandchild_id];
    for request_id in layers {
        assert_eq!(
            stack_request(state, request_id).await.state(),
            RequestState::Open
        );
    }
    let extended_parent = fixture.extend_parent().await;
    let extended_child = stack_request(state, &fixture.child_id).await;
    assert_eq!(
        extended_child.change().unwrap().stack_status,
        RequestStackStatus::ParentExtended
    );
    assert_eq!(
        extended_child.change().unwrap().base,
        child.change().unwrap().base
    );
    assert_eq!(fixture.latest_child_revision().await, child_revision);
    assert_eq!(
        state
            .metadata
            .requests()
            .request_check_evaluation(&fixture.child_id, &fixture.child_head)
            .await
            .unwrap()
            .unwrap(),
        child_checks
    );
    let parent_authorization = authorize_layer(state, &fixture.parent_id).await;
    assert_eq!(parent_authorization["head_oid"], extended_parent);
    let restarted = state.clone();
    for offset in [10, 20, 30] {
        crate::use_cases::request_auto_merge::reconcile_once(&restarted, now + offset)
            .await
            .unwrap();
        let mut landed = Vec::new();
        for request_id in layers {
            landed.push(stack_request(state, request_id).await.state() == RequestState::Merged);
        }
        assert!(
            landed.windows(2).all(|pair| pair[0] || !pair[1]),
            "{landed:?}"
        );
    }
    let parent = stack_request(state, &fixture.parent_id).await;
    let landed_child = stack_request(state, &fixture.child_id).await;
    let grandchild = stack_request(state, &grandchild_id).await;
    for request in [&parent, &landed_child, &grandchild] {
        assert_eq!(request.state(), RequestState::Merged);
    }
    for (request_id, authorization_id) in [&fixture.child_id, &grandchild_id]
        .into_iter()
        .zip(authorizations)
    {
        let intent = state
            .metadata
            .requests()
            .request_auto_merge_intent(request_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(intent.id, authorization_id);
        assert_eq!(intent.status, RequestAutoMergeIntentStatus::Fulfilled);
    }
    assert_eq!(
        landed_child.change().unwrap().base.review_base_oid(),
        fixture.parent_pin
    );
    assert_eq!(
        grandchild.change().unwrap().base.review_base_oid(),
        fixture.child_head
    );
    assert_eq!(fixture.latest_child_revision().await, child_revision);
    assert_eq!(
        state
            .metadata
            .requests()
            .latest_request_revision(&grandchild_id)
            .await
            .unwrap()
            .unwrap(),
        grandchild_revision
    );
    let merged_mains = [&parent, &landed_child, &grandchild]
        .map(|request| request.merged_main_oid().unwrap().to_string());
    assert_eq!(
        merged_mains
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    for (path, content) in [
        ("/parent-fixup.txt", "parent extension\n"),
        ("/child.txt", "child layer\n"),
        ("/grandchild.txt", "grandchild layer\n"),
    ] {
        assert_eq!(fixture.main_file(path).await.as_deref(), Some(content));
    }
    assert_eq!(
        crate::use_cases::request_auto_merge::reconcile_once(&restarted, now + 40)
            .await
            .unwrap(),
        0
    );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retargeted_child_requires_fresh_github_confirmation_before_automatic_landing() {
    use super::super::fake_github::{GITHUB_REPOSITORY_ID, check_run};
    use super::super::git_request_refs::github_checks::{
        REQUIRED_CHECK, connect_github, push_pass,
    };
    use std::sync::atomic::Ordering;

    let mut fixture = NativeStackFixture::create().await;
    let fake = connect_github(&mut fixture.state, &[REQUIRED_CHECK]).await;
    fixture.native.state = fixture.state.clone();
    fixture.native.app = router(fixture.state.clone());
    let state = &fixture.state;
    let repo = state
        .metadata
        .repositories()
        .repository_record(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    let mut tested = Vec::new();
    for request_id in [&fixture.parent_id, &fixture.child_id] {
        state
            .metadata
            .requests()
            .forget_request_check_evaluations_for_tests(request_id)
            .await
            .unwrap();
        let request = stack_request(state, request_id).await;
        let evaluation = crate::use_cases::request_checks::checks_view(state, &repo, &request)
            .await
            .unwrap()
            .evaluation
            .unwrap();
        assert!(evaluation.asks_github(), "{evaluation:?}");
        tested.push(evaluation.tested_oid);
    }
    state.check_refreshes.settled().await;
    push_pass(state, unix_now()).await;
    for (run_id, tested_oid) in [(1, &tested[0]), (2, &tested[1])] {
        fake.report_check_runs(
            tested_oid,
            vec![check_run(
                run_id,
                REQUIRED_CHECK,
                tested_oid,
                Some("success"),
            )],
        );
        crate::use_cases::github::check_results::refresh_checks_for_delivery(
            state,
            GITHUB_REPOSITORY_ID,
            tested_oid,
        )
        .await
        .unwrap();
    }
    let enabled = authorize_layer(state, &fixture.child_id).await;
    assert_eq!(enabled["intent"]["status"], "Active");
    let evaluation = || async {
        state
            .metadata
            .requests()
            .request_check_evaluation(&fixture.child_id, &fixture.child_head)
            .await
            .unwrap()
            .unwrap()
    };
    let reviewed_checks = evaluation().await;
    assert_eq!(reviewed_checks.tested_oid, tested[1]);
    let landed = merge_stack_request(state, &fixture.parent_id, &fixture.parent_pin).await;
    assert_eq!(landed.status(), StatusCode::OK);
    let retargeted_checks = evaluation().await;
    assert_eq!(retargeted_checks.id, reviewed_checks.id);
    assert_eq!(
        retargeted_checks.review_base_oid,
        reviewed_checks.review_base_oid
    );
    assert_eq!(retargeted_checks.tested_oid, reviewed_checks.tested_oid);
    assert_eq!(retargeted_checks.revision_id, reviewed_checks.revision_id);
    state
        .metadata
        .requests()
        .age_github_check_reads_for_tests(TEST_REPO_ID, 120)
        .await
        .unwrap();
    fake.report_check_runs(
        &tested[1],
        vec![
            check_run(2, REQUIRED_CHECK, &tested[1], Some("success")),
            check_run(3, REQUIRED_CHECK, &tested[1], Some("failure")),
        ],
    );
    let reads_before = fake.check_run_reads.load(Ordering::SeqCst);
    let now = unix_now();
    let reconcile =
        |now_unix| crate::use_cases::request_auto_merge::reconcile_once(state, now_unix);
    assert_eq!(reconcile(now).await.unwrap(), 1);
    assert!(fake.check_run_reads.load(Ordering::SeqCst) > reads_before);
    reconcile(now + 20).await.unwrap();
    let stopped = auto_merge_response(state, &fixture.child_id).await;
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["intent"]["reason"], "ChecksFailed");
    assert_eq!(stopped["intent"]["id"], enabled["intent"]["id"]);
    assert_eq!(
        stack_request(state, &fixture.child_id).await.state(),
        scope_domain::requests::RequestState::Open
    );
    assert_eq!(fixture.main_file("/child.txt").await, None);
    assert_eq!(
        fixture.main_file("/parent.txt").await.as_deref(),
        Some("parent layer\n")
    );
}
