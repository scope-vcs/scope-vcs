use super::super::fake_github::{
    INSTALLATION_ID, InstallationState, WEBHOOK_SECRET, reconnect_test_repository, webhook,
};
use super::*;
use scope_api_contract::routes::repo_request_auto_merge;
use scope_postgres::db::RecordRequestChecksCommand;
use std::sync::atomic::Ordering;

async fn record_github_checks(state: &AppState, request_id: &str, tested: &str, names: &[&str]) {
    let requests = state.metadata.requests();
    let request = stored_request(state, request_id).await;
    let head = request.change().unwrap().head_oid.clone();
    let revision = requests
        .record_request_revision(scope_domain::requests::RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: request.id.clone(),
            actor_user_id: test_owner_id(),
            expected_old_head_oid: Some(head.clone()),
            new_head_oid: head,
            git_facts: scope_domain::requests::RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: format!("event_{request_id}_checks"),
            body: None,
            now_unix: unix_now(),
        })
        .await
        .unwrap()
        .revision;
    let context =
        scope_domain::requests::RequestCheckContext::for_revision(&request, &revision).unwrap();
    let required = names
        .iter()
        .map(|name| name.to_string())
        .collect::<Vec<_>>();
    let mut evaluation = scope_domain::requests::RequestCheckPlan::evaluate_github(
        &request,
        &context,
        &scope_domain::views::Views::builtin(),
        scope_domain::requests::GitHubRequestChecks {
            github_repository_id: GITHUB_REPOSITORY_ID,
            tested: scope_domain::requests::GitHubTestedCommit::Export {
                oid: tested.to_string(),
            },
            required_check_names: &required,
        },
        None,
        unix_now(),
    )
    .unwrap()
    .evaluation;
    evaluation.approve(unix_now()).unwrap();
    requests
        .record_request_checks(RecordRequestChecksCommand {
            expected_canonical_main_oid: requests.request_check_base(TEST_REPO_ID).await.unwrap(),
            repository_incarnation: state
                .repository_incarnation(TEST_REPO_ID)
                .await
                .unwrap()
                .unwrap(),
            evaluation,
            push_to_github: false,
        })
        .await
        .unwrap();
}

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
async fn a_new_revision_checks_workflows_in_staging_and_replaces_older_green_results() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let first_tested = request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");

    let revision_repos = || {
        fs::read_dir(state.repository_engine.cache_root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().starts_with("revision-"))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before_push = revision_repos();
    let second_head = request
        .revise_files(&[("/.github/workflows/ci.yml", b"on: push\n")])
        .await;
    let evaluation = request.evaluation().await;
    assert_eq!(evaluation.changes_github_workflows, Some(true));
    assert_ne!(evaluation.tested_oid, first_tested);
    assert_eq!(
        revision_repos(),
        before_push,
        "push checks and diff stats must not materialize a revision repo"
    );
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

const CLOCK_LEAD_OVER_SLOW_PUSHES_SECS: u64 = 60 * 60;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_push_retries_with_backoff_then_gives_up_with_its_last_error() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    fs::remove_dir_all(fake.repository_path()).unwrap();

    let now = unix_now() + CLOCK_LEAD_OVER_SLOW_PUSHES_SECS;
    assert_eq!(push_pass(state, now).await, 1);
    let retrying = request.checks().await["github_push"].clone();
    assert_eq!(retrying["state"], "sending");
    assert!(
        retrying["error"]
            .as_str()
            .unwrap()
            .starts_with("GitHub refused the push"),
        "{retrying}"
    );
    assert_eq!(push_pass(state, now + 29).await, 0);
    let mut at = now + 1;
    for delay in [30, 120, 600, 1800] {
        at += delay;
        assert_eq!(push_pass(state, at).await, 1, "after {delay} seconds");
    }
    let failed = request.checks().await["github_push"].clone();
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["error"]
            .as_str()
            .unwrap()
            .starts_with("GitHub refused the push")
    );
    assert_eq!(push_pass(state, at + 24 * 60 * 60).await, 0);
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
async fn the_reconciler_reads_results_a_delivery_never_announced() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    push_pass(state, unix_now()).await;
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );
    assert_eq!(
        request.checks().await["mergeability"]["status"],
        "ChecksPending"
    );

    let mut events = state.repo_events.subscribe(TEST_REPO_ID);
    let now = unix_now();
    assert_eq!(
        github::check_results::reconcile_github_checks_once(state, now)
            .await
            .unwrap(),
        1
    );
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");
    assert!(matches!(events.try_recv().unwrap().event.kind,
        crate::repo_events::RepoChangeKind::RequestStateChanged { request_id, .. }
        if request_id == request.request_id));
    assert!(events.try_recv().is_err());
    assert_eq!(
        github::check_results::reconcile_github_checks_once(state, now + 120)
            .await
            .unwrap(),
        0
    );
    assert_eq!(fake.check_run_reads.load(Ordering::SeqCst), 1);

    fake.report_check_runs(
        &head,
        vec![
            check_run(1, REQUIRED_CHECK, &head, Some("success")),
            check_run(2, REQUIRED_CHECK, &head, Some("failure")),
        ],
    );
    assert_eq!(
        github::check_results::reconcile_github_checks_once(state, now + 600)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        request.checks().await["mergeability"]["status"],
        "ChecksFailed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_reads_stale_green_checks_again_and_refuses_when_github_cannot_answer() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    push_pass(state, unix_now()).await;
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");

    state
        .metadata
        .requests()
        .age_github_check_reads_for_tests(TEST_REPO_ID, 120)
        .await
        .unwrap();
    fake.check_runs_unavailable.store(true, Ordering::SeqCst);
    let unreachable = merge(state, &request.request_id).await;
    assert_eq!(unreachable.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response_json(unreachable).await["message"],
        "Scope could not confirm this request's CI results with GitHub. Try again."
    );

    fake.check_runs_unavailable.store(false, Ordering::SeqCst);
    fake.report_check_runs(
        &head,
        vec![
            check_run(1, REQUIRED_CHECK, &head, Some("success")),
            check_run(2, REQUIRED_CHECK, &head, Some("failure")),
        ],
    );
    assert_eq!(
        expect_json(
            merge(state, &request.request_id).await,
            StatusCode::CONFLICT
        )
        .await["message"],
        "a required result did not succeed"
    );
    assert_eq!(
        request.checks().await["mergeability"]["status"],
        "ChecksFailed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_asks_github_before_refusing_checks_saved_as_pending() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    push_pass(state, unix_now()).await;
    assert_eq!(
        request.checks().await["mergeability"]["status"],
        "ChecksPending"
    );
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );

    assert_eq!(
        expect_json(merge(state, &request.request_id).await, StatusCode::OK).await["request"]["state"],
        "Merged"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repository_reconnected_to_another_github_repository_ignores_the_old_runs() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");

    let requests = state.metadata.requests();
    let previous = requests
        .request_check_evaluation(&request.request_id, &request.head())
        .await
        .unwrap()
        .unwrap();
    reconnect_test_repository(state, GITHUB_REPOSITORY_ID + 1, "octo/other", 0).await;
    assert!(
        requests
            .request_check_evaluation(&request.request_id, &request.head())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        request.checks().await["mergeability"]["status"],
        "ChecksNotEvaluated"
    );
    let mut recovery_cursor = Default::default();
    assert_eq!(
        crate::use_cases::request_checks::reconcile_request_checks_once(
            state,
            &mut recovery_cursor
        )
        .await
        .unwrap(),
        1
    );
    let checks = request.checks().await;
    assert_eq!(checks["checks"][0]["status"], serde_json::Value::Null);
    assert_eq!(checks["mergeability"]["status"], "ChecksPending");
    let renewed = requests
        .request_check_evaluation(&request.request_id, &request.head())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(renewed.id, previous.id);
    assert_eq!(renewed.github_repository_id, Some(GITHUB_REPOSITORY_ID + 1));
    assert_eq!(renewed.revision_id, previous.revision_id);
    assert_eq!(renewed.checks, previous.checks);
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "DO $$ BEGIN IF NOT EXISTS (
            SELECT 1 FROM scope_request_check_evaluations
            WHERE id = '{}' AND github_repository_id = {}
        ) THEN RAISE EXCEPTION 'previous destination evidence was discarded'; END IF; END $$",
            previous.id, GITHUB_REPOSITORY_ID,
        ))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_whose_claim_lapsed_neither_pushes_nor_records() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let requests = state.metadata.requests();
    let now = unix_now();
    let push = requests
        .claim_due_github_pushes("first_claim", now, now + 10, 1)
        .await
        .unwrap()
        .remove(0);
    requests
        .claim_due_github_pushes("second_claim", now + 10, now + 100, 1)
        .await
        .unwrap();

    github::pushes::run_claimed_push(state, &push, "first_claim", now).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
    let latest = requests
        .request_state_snapshot(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &request.request_id,
            Some(&test_owner_id()),
        )
        .await
        .unwrap()
        .github_push
        .unwrap();
    assert_eq!(
        latest.state,
        scope_domain::requests::GitHubPushState::Running
    );
    assert_eq!(latest.attempts, 2);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_required_checks_a_maintainers_head_still_runs_the_workflows() {
    let request = owner_request(&[]).await;
    let checks = request.checks().await;
    assert_eq!(checks["state"], "no-checks");
    assert_eq!(checks["mergeability"]["status"], "Ready");
    assert_eq!(checks["github_push"]["state"], "sending");
    assert_eq!(push_pass(&request.state, unix_now()).await, 1);
    assert_eq!(
        request.fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deliveries_about_unknown_repositories_or_commits_are_acknowledged() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    deliver_check_run(
        &request.state,
        GITHUB_REPOSITORY_ID + 1,
        &request.tested().await,
    )
    .await;
    deliver_check_run(&request.state, GITHUB_REPOSITORY_ID, &"f".repeat(40)).await;
    assert_eq!(request.fake.check_run_reads.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_gives_up_when_the_connection_changes_and_reconnecting_sends_it_again() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let requests = state.metadata.requests();
    let original_evaluation = requests
        .request_check_evaluation(&request.request_id, &request.head())
        .await
        .unwrap()
        .unwrap();
    let now = unix_now();
    let push = requests
        .claim_due_github_pushes("claim", now, now + 600, 1)
        .await
        .unwrap()
        .remove(0);
    state
        .metadata
        .repositories()
        .disconnect_github_repository(TEST_REPO_ID, &test_owner_id())
        .await
        .unwrap();
    github::pushes::run_claimed_push(state, &push, "claim", now).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
    assert_eq!(request.checks().await["github_push"]["state"], "failed");

    connect_test_repository(state, GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME, 0).await;
    assert_eq!(
        requests
            .request_check_evaluation(&request.request_id, &request.head())
            .await
            .unwrap()
            .unwrap(),
        original_evaluation
    );
    assert_eq!(request.checks().await["github_push"]["state"], "sending");
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_the_repository_deletes_the_branches_it_pushed() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );

    let deleted = api_request(
        router(state.clone()),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_waits_for_a_read_still_asking_github() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");

    let commit = scope_postgres::db::GitHubCheckCommit {
        repo_id: TEST_REPO_ID.to_string(),
        github_repository_id: GITHUB_REPOSITORY_ID,
        commit_oid: head.clone(),
    };
    state
        .metadata
        .requests()
        .start_github_check_read(&commit)
        .await
        .unwrap();
    fake.report_check_runs(
        &head,
        vec![
            check_run(1, REQUIRED_CHECK, &head, Some("success")),
            check_run(2, REQUIRED_CHECK, &head, Some("failure")),
        ],
    );
    assert_eq!(
        expect_json(
            merge(state, &request.request_id).await,
            StatusCode::CONFLICT
        )
        .await["message"],
        "a required result did not succeed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commit_is_read_every_two_minutes_while_any_request_testing_it_is_pending() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    let requests = state.metadata.requests();
    let mut other = requests
        .request_for_tests(&request.request_id)
        .await
        .unwrap()
        .unwrap();
    other.id = "req_shared_commit".into();
    other.change_mut().unwrap().branch_name = "shared-commit".into();
    requests
        .insert_request_for_tests(other.clone())
        .await
        .unwrap();
    record_github_checks(state, &other.id, &head, &[REQUIRED_CHECK, "ci / lint"]).await;
    fake.report_check_runs(
        &head,
        vec![check_run(1, REQUIRED_CHECK, &head, Some("success"))],
    );

    let now = unix_now();
    assert_eq!(
        github::check_results::reconcile_github_checks_once(state, now)
            .await
            .unwrap(),
        1
    );
    assert_eq!(request.checks().await["mergeability"]["status"], "Ready");
    assert_eq!(
        github::check_results::reconcile_github_checks_once(state, now + 120)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_of_a_head_the_maintainer_did_not_review_is_refused() {
    let request = contributor_request(&[REQUIRED_CHECK]).await;
    let state = &request.state;
    let refused = api_request(
        router(state.clone()),
        "POST",
        &scope_api_contract::routes::repo_request_checks_approve(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &request.request_id,
        ),
        Some(&reader()),
        Some(&serde_json::json!({ "expected_head_oid": "0".repeat(40) }).to_string()),
    )
    .await;
    assert_eq!(
        expect_json(refused, StatusCode::CONFLICT).await["message"],
        "This request has a new revision. Review it before approving its CI."
    );
    assert_eq!(
        checks(state, &request.request_id, &reader()).await["state"],
        "awaiting-approval"
    );
    assert_eq!(push_pass(state, unix_now()).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pushed_head_without_any_run_says_no_workflow_started_after_ten_minutes() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake, head) = (&request.state, &request.fake, request.tested().await);
    let claim_now = unix_now();
    let now = claim_now.saturating_sub(2);
    let requests = state.metadata.requests();
    let push = requests
        .claim_due_github_pushes("claim", claim_now, claim_now + 600, 1)
        .await
        .unwrap()
        .remove(0);
    github::pushes::run_claimed_push(state, &push, "claim", now).await;
    assert_eq!(fake.branch_head(&request.branch()), Some(head.clone()));
    let sent = requests
        .request_state_snapshot(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &request.request_id,
            Some(&test_owner_id()),
        )
        .await
        .unwrap()
        .github_push
        .unwrap();
    assert!(
        sent.updated_at_unix > now,
        "{} > {now}",
        sent.updated_at_unix
    );
    assert_eq!(request.checks().await["message"], serde_json::Value::Null);

    let request_id = request.request_id.as_str();
    let message_at = |now_unix| async move {
        let snapshot = state
            .metadata
            .requests()
            .request_state_snapshot(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                request_id,
                Some(&test_owner_id()),
            )
            .await
            .unwrap();
        crate::http::request_checks::snapshot_response(
            state,
            &snapshot,
            crate::http::request_state::viewer(&snapshot),
            now_unix,
        )
        .unwrap()
        .message
    };
    let later = unix_now() + scope_domain::requests::GITHUB_WORKFLOWS_START_WITHIN_SECS;
    assert_eq!(
        message_at(later).await.as_deref(),
        Some(scope_domain::requests::NO_GITHUB_WORKFLOWS_STARTED)
    );

    fake.report_check_runs(&head, vec![check_run(1, "lint", &head, None)]);
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &head).await;
    assert_eq!(message_at(later).await, None);
}
