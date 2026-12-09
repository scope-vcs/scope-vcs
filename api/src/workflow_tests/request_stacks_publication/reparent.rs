use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_reparent_and_main_escape_publish_rebased_layers_after_dependencies_close() {
    let fixture = PrivateStackFixture::create("private-stack-reparent-main-escape").await;
    let original = fixture.latest_child_revision().await;
    let child = stack_request(&fixture.state, &fixture.child_id).await;
    close_request(&fixture.state, &fixture.parent_id).await;
    assert_eq!(
        stack_request(&fixture.state, &fixture.child_id)
            .await
            .change()
            .unwrap()
            .stack_status,
        RequestStackStatus::ParentClosed
    );
    for headers in [
        vec![
            "Scope-Request-Base: main:not-an-oid".to_string(),
            format!(
                "Scope-Request-Base-Version: {}",
                child.change().unwrap().base_version
            ),
        ],
        vec![
            format!(
                "Scope-Request-Base: main:{}",
                child.change().unwrap().main_ancestor_oid
            ),
            format!(
                "Scope-Request-Base-Version: {}",
                child.change().unwrap().base_version
            ),
            "Scope-Request-Parent-Base-Version: 1".to_string(),
        ],
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/git/private/owner/repo/git-receive-pack")
            .header(AUTHORIZATION, bearer_header());
        for header in headers {
            let (name, value) = header.split_once(": ").unwrap();
            request = request.header(name, value);
        }
        let response = router(fixture.state.clone())
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(fixture.latest_child_revision().await, original);
    reset_stack_source(&fixture.source, &child.change().unwrap().main_ancestor_oid);
    let replacement_id = start_private_request(&fixture.state, "replacement-parent", None).await;
    commit_file(
        &fixture.source,
        "replacement.txt",
        "replacement parent layer\n",
    );
    assert_git_push(
        &fixture.source,
        &fixture.remote,
        "replacement-parent",
        None,
        &[],
    );
    submit_private_request(&fixture.state, &replacement_id).await;
    let replacement = stack_request(&fixture.state, &replacement_id).await;
    let replacement_revision = fixture
        .state
        .metadata
        .requests()
        .latest_request_revision(&replacement_id)
        .await
        .unwrap()
        .unwrap();
    rebase_layer(
        &fixture,
        &fixture.child_head,
        &fixture.parent_pin,
        &replacement.change().unwrap().head_oid,
    );
    assert!(
        !crate::git::command::git_is_ancestor(
            &fixture.source,
            &fixture.parent_pin,
            "HEAD",
            "prove reparent drops obsolete pin"
        )
        .unwrap()
    );
    assert_git_push(
        &fixture.source,
        &fixture.remote,
        "stack-child",
        Some(&fixture.child_head),
        &base_publication_headers(
            &replacement,
            &replacement_revision,
            child.change().unwrap().base_version,
        ),
    );
    let reparented = stack_request(&fixture.state, &fixture.child_id).await;
    let reparented_revision = fixture.latest_child_revision().await;
    assert_ne!(reparented.change().unwrap().head_oid, fixture.child_head);
    assert_eq!(reparented.change().unwrap().stack_depth, 2);
    assert_eq!(
        reparented.change().unwrap().base_version,
        child.change().unwrap().base_version + 1
    );
    assert_eq!(
        reparented.change().unwrap().base,
        RequestBase::Request {
            request_id: replacement.id.clone(),
            revision_id: replacement_revision.id.clone(),
            head_oid: replacement.change().unwrap().head_oid.clone(),
        }
    );
    assert_eq!(reparented_revision.base, reparented.change().unwrap().base);
    assert_child_layer(
        &fixture.state,
        &fixture.child_id,
        &replacement.change().unwrap().head_oid,
    )
    .await;
    assert_eq!(
        fixture
            .state
            .metadata
            .requests()
            .request_revision(&fixture.child_id, &original.id)
            .await
            .unwrap(),
        Some(original.clone())
    );
    close_request(&fixture.state, &replacement_id).await;
    let current_main = advance_main(&fixture, &child.change().unwrap().main_ancestor_oid).await;
    rebase_layer(
        &fixture,
        &reparented.change().unwrap().head_oid,
        &replacement.change().unwrap().head_oid,
        &current_main,
    );
    let stale = git_push_output(
        &fixture.source,
        &fixture.remote,
        "stack-child",
        Some(&reparented.change().unwrap().head_oid),
        &main_publication_headers(
            &child.change().unwrap().main_ancestor_oid,
            reparented.change().unwrap().base_version,
        ),
    );
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("main moved"));
    assert_eq!(fixture.latest_child_revision().await, reparented_revision);
    assert_git_push(
        &fixture.source,
        &fixture.remote,
        "stack-child",
        Some(&reparented.change().unwrap().head_oid),
        &main_publication_headers(&current_main, reparented.change().unwrap().base_version),
    );
    let escaped = stack_request(&fixture.state, &fixture.child_id).await;
    let escaped_revision = fixture.latest_child_revision().await;
    assert_eq!(
        escaped.change().unwrap().stack_status,
        RequestStackStatus::Main
    );
    assert_eq!(escaped.change().unwrap().stack_depth, 1);
    assert_eq!(
        escaped.change().unwrap().base_version,
        reparented.change().unwrap().base_version + 1
    );
    assert_eq!(
        escaped.change().unwrap().base,
        RequestBase::Main {
            review_base_oid: current_main.clone()
        }
    );
    assert_eq!(escaped_revision.base, escaped.change().unwrap().base);
    assert_ne!(escaped_revision.id, reparented_revision.id);
    assert_child_layer(&fixture.state, &fixture.child_id, &current_main).await;
    assert!(
        !crate::git::command::git_is_ancestor(
            &fixture.source,
            &replacement.change().unwrap().head_oid,
            &escaped.change().unwrap().head_oid,
            "prove main escape drops replacement pin"
        )
        .unwrap()
    );
    assert_eq!(
        fixture
            .state
            .metadata
            .requests()
            .request_revision(&fixture.child_id, &reparented_revision.id)
            .await
            .unwrap(),
        Some(reparented_revision)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_head_main_context_receipt_survives_former_parent_closure_and_main_movement() {
    let mut fixture = PrivateStackFixture::create("private-stack-main-context-receipt").await;
    let child = stack_request(&fixture.state, &fixture.child_id).await;
    let original = fixture.latest_child_revision().await;
    let body = serde_json::json!({
        "operation_key": "same-head-main-context",
        "base": {"kind": "main", "review_base_oid": child.change().unwrap().main_ancestor_oid},
        "expected_head_oid": child.change().unwrap().head_oid,
        "expected_revision_id": original.id,
        "expected_base_version": child.change().unwrap().base_version,
    });
    let path = format!(
        "/v1/repos/owner/repo/requests/{}/revision-context",
        fixture.child_id
    );
    let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
    fixture.state.product_analytics = analytics;
    let accepted = api_request(
        router(fixture.state.clone()),
        "POST",
        &path,
        Some(&bearer_header()),
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(accepted.status(), StatusCode::OK);
    let accepted = response_json(accepted).await;
    let saved = fixture.latest_child_revision().await;
    let main_based = stack_request(&fixture.state, &fixture.child_id).await;
    assert_ne!(saved.id, original.id);
    assert_eq!(saved.new_head_oid, child.change().unwrap().head_oid);
    assert_eq!(
        saved.base,
        RequestBase::Main {
            review_base_oid: child.change().unwrap().main_ancestor_oid.clone()
        }
    );
    assert_eq!(main_based.change().unwrap().stack_depth, 1);
    assert_eq!(
        main_based.change().unwrap().base_version,
        child.change().unwrap().base_version + 1
    );
    let mut unchanged = body.clone();
    unchanged["operation_key"] = serde_json::json!("another-identical-main-context");
    unchanged["expected_revision_id"] = serde_json::json!(saved.id);
    unchanged["expected_base_version"] =
        serde_json::json!(main_based.change().unwrap().base_version);
    let rejected = api_request(
        router(fixture.state.clone()),
        "POST",
        &path,
        Some(&bearer_header()),
        Some(&unchanged.to_string()),
    )
    .await;
    assert_eq!(rejected.status(), StatusCode::CONFLICT);
    assert_eq!(fixture.latest_child_revision().await, saved);
    close_request(&fixture.state, &fixture.parent_id).await;
    let moved_main = advance_main(&fixture, &child.change().unwrap().main_ancestor_oid).await;
    assert_ne!(moved_main, child.change().unwrap().main_ancestor_oid);
    let replayed = api_request(
        router(fixture.state.clone()),
        "POST",
        &path,
        Some(&bearer_header()),
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(replayed.status(), StatusCode::OK);
    assert_eq!(
        response_json(replayed).await["revision_id"],
        accepted["revision_id"]
    );
    assert_eq!(fixture.latest_child_revision().await, saved);
    assert_eq!(
        recording
            .event_names()
            .into_iter()
            .filter(|name| *name == "request:revision_create")
            .count(),
        1
    );
}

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_whose_head_objects_are_gone_is_not_reopened() {
    let fixture = PrivateStackFixture::create("private-stack-reopen-missing-objects").await;
    close_request(&fixture.state, &fixture.child_id).await;
    fixture
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "DELETE FROM scope_git_pool_packs WHERE request_id = '{}'",
            fixture.child_id
        ))
        .await
        .unwrap();
    let replica = fixture.state.replica_for_tests();

    let refused = api_request(
        router(replica.clone()),
        "POST",
        &format!("/v1/repos/owner/repo/requests/{}/reopen", fixture.child_id),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert!(
        response_json(refused).await["message"]
            .as_str()
            .unwrap()
            .contains("start a new request")
    );
    assert_eq!(
        stack_request(&replica, &fixture.child_id).await.state(),
        scope_domain::requests::RequestState::Closed
    );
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

fn rebase_layer(fixture: &PrivateStackFixture, head: &str, old_pin: &str, new_pin: &str) {
    reset_stack_source(&fixture.source, head);
    run_git(
        Some(&fixture.source),
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "rebase",
            "--onto",
            new_pin,
            old_pin,
        ],
        "rebase child layer onto selected base",
    )
    .unwrap();
}

fn main_publication_headers(main: &str, base_version: u64) -> Vec<String> {
    vec![
        format!("Scope-Request-Base: main:{main}"),
        format!("Scope-Request-Base-Version: {base_version}"),
    ]
}

async fn advance_main(fixture: &PrivateStackFixture, main: &str) -> String {
    reset_stack_source(&fixture.source, main);
    commit_file(
        &fixture.source,
        "main-movement.txt",
        "independent main movement\n",
    );
    let head = git_head_oid(&fixture.source);
    let intent = create_test_push_intent(&fixture.state, &test_owner_id(), &head).await;
    assert_git_push(
        &fixture.source,
        &fixture.remote,
        DEFAULT_GIT_BRANCH,
        None,
        &[format!("X-Scope-Push-Intent: {intent}")],
    );
    head
}
