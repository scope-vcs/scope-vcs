use super::super::fake_github::{INSTALLATION_ID, InstallationState, WEBHOOK_SECRET, webhook};
use super::*;
use scope_api_contract::routes::repo_request_auto_merge;
use std::sync::atomic::Ordering;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_maintainers_push_reaches_github_and_github_results_decide_the_merge() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);

    let waiting = request.checks().await;
    assert_eq!(waiting["state"], "started");
    assert_eq!(waiting["can_approve"], false);
    assert_eq!(
        waiting["checks"],
        serde_json::json!([{
            "name": REQUIRED_CHECK,
            "status": null, "conclusion": null, "details_url": null, "run": null,
        }])
    );
    assert_eq!(waiting["github_push"]["state"], "sending");
    assert_eq!(waiting["github_push"]["branch"], request.branch());
    assert_eq!(waiting["outcome"], "pending");
    assert_eq!(waiting["mergeability"]["status"], "ChecksPending");

    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), Some(head.clone()));
    assert_eq!(request.checks().await["github_push"]["state"], "sent");

    fake.report_check_runs(&head, vec![check_run(1, REQUIRED_CHECK, &head, None)]);
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    assert_eq!(fake.check_run_reads.load(Ordering::SeqCst), 1);
    let running = request.checks().await;
    assert_eq!(running["checks"][0]["status"], "in_progress");
    assert_eq!(
        running["checks"][0]["details_url"],
        format!("https://github.com/{GITHUB_FULL_NAME}/actions/runs/1")
    );

    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("failure"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    let failed = request.checks().await;
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["mergeability"]["status"], "ChecksFailed");
    assert_eq!(
        expect_json(
            merge(state, &request.request_id).await,
            StatusCode::CONFLICT
        )
        .await["message"],
        "a required result did not succeed"
    );

    fake.report_check_runs(
        &head,
        vec![
            check_run(1, REQUIRED_CHECK, &head, Some("failure")),
            check_run(2, REQUIRED_CHECK, &head, Some("success")),
        ],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    let passed = request.checks().await;
    assert_eq!(passed["outcome"], "clear");
    assert_eq!(passed["mergeability"]["status"], "Ready");
    expect_json(merge(state, &request.request_id).await, StatusCode::OK).await;

    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_revision_checks_workflows_and_replaces_older_green_results() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let first_tested = request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");

    let second_head = request
        .revise_files(&[("/.github/workflows/ci.yml", b"on: push\n")])
        .await;
    let evaluation = request.evaluation().await;
    assert_eq!(evaluation.changes_github_workflows, Some(true));
    assert_ne!(evaluation.tested_oid, first_tested);
    let totals = state
        .metadata
        .requests()
        .current_request_diff_totals(std::slice::from_ref(&request.request_id))
        .await
        .unwrap();
    assert!(totals.contains_key(&request.request_id));
    let revised = request.checks().await;
    assert_eq!(revised["head_oid"], second_head);
    assert_eq!(revised["checks"][0]["status"], serde_json::Value::Null);
    assert_eq!(revised["mergeability"]["status"], "ChecksPending");

    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(evaluation.tested_oid)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_checks_gate_auto_merge_and_a_passing_rerun_completes_it() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    push_pass(state, unix_now()).await;
    let auto_merge = |method: &'static str, body: Option<String>| {
        let state = state.clone();
        let route = repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id);
        async move {
            expect_json(
                api_request(
                    router(state),
                    method,
                    &route,
                    Some(&bearer_header()),
                    body.as_deref(),
                )
                .await,
                StatusCode::OK,
            )
            .await
        }
    };
    let authorize = |ready: serde_json::Value| {
        Some(
            serde_json::json!({
                "expected_revision_id": ready["revision_id"],
                "expected_head_oid": request.head(),
            })
            .to_string(),
        )
    };
    let reconcile = |now| crate::use_cases::request_auto_merge::reconcile_once(state, now);

    let active = auto_merge("POST", authorize(auto_merge("GET", None).await)).await;
    assert_eq!(active["intent"]["status"], "Active");
    assert_eq!(active["waiting_reason"], "Waiting for CI to finish");

    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("failure"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    reconcile(unix_now() + 1).await.unwrap();
    let stopped = auto_merge("GET", None).await;
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["intent"]["reason"], "ChecksFailed");

    fake.report_check_runs(
        &head,
        vec![
            check_run(1, REQUIRED_CHECK, &head, Some("failure")),
            check_run(2, REQUIRED_CHECK, &head, Some("success")),
        ],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    let active = auto_merge("POST", authorize(auto_merge("GET", None).await)).await;
    assert_eq!(active["intent"]["status"], "Active");
    reconcile(unix_now() + 2).await.unwrap();
    assert_eq!(
        auto_merge("GET", None).await["intent"]["status"],
        "Fulfilled"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disconnected_repository_cannot_pass_its_checks_and_gives_up_pushing() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let state = &request.state;
    request
        .fake
        .installation_states
        .lock()
        .unwrap()
        .insert(INSTALLATION_ID, InstallationState::Uninstalled);
    let uninstalled = webhook(
        state,
        "installation",
        serde_json::json!({ "action": "deleted", "installation": { "id": INSTALLATION_ID } }),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(uninstalled.status(), StatusCode::NO_CONTENT);

    let checks = request.checks().await;
    assert_eq!(checks["mergeability"]["status"], "ChecksConfigurationError");
    assert!(
        checks["message"]
            .as_str()
            .unwrap()
            .contains("no longer connected to GitHub")
    );
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let push = request.checks().await["github_push"].clone();
    assert_eq!(push["state"], "failed");
    assert!(
        push["error"]
            .as_str()
            .unwrap()
            .contains("no longer connected")
    );
}
