use super::super::repo_events::{events_before_home_update, subscribe};
use super::*;
use crate::after_commit::AfterCommit;
use scope_postgres::db::{
    ClaimDueRequestAutoMergesCommand, ClaimedRequestAutoMerge, ReleaseRequestAutoMergeClaimCommand,
};
use std::sync::atomic::Ordering;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_maintainers_push_reaches_github_and_github_results_decide_the_merge() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let requests = state.metadata.requests();
    let recovering = requests.requests_needing_check_recovery(None, 100).await;
    assert!(
        recovering
            .unwrap()
            .iter()
            .all(|r| r.id != request.request_id)
    );
    let evaluation = request.evaluation().await;
    assert!(evaluation.asks_github(), "{evaluation:?}");
    assert!(evaluation.check_commit_base.is_none());
    assert_ne!(evaluation.tested_oid, request.head());
    assert_eq!(evaluation.changes_github_workflows, Some(false));
    let unrelated: [(&str, &[u8]); 1] = [("/unrelated.md", b"unrelated\n")];
    request
        .native
        .push_files("private", &owner(), &unrelated)
        .await;
    assert_eq!(request.current_evaluation().await.id, evaluation.id);
    let head = evaluation.tested_oid;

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
    assert_eq!(
        github_file(fake, &head, "request.txt").as_deref(),
        Some("request work\n")
    );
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
        merge(state, &request.request_id)
            .expect(StatusCode::CONFLICT)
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
    merge(state, &request.request_id).ok().await;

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
    let state = &request.state;
    push_pass(state, unix_now()).await;

    let active = request.enable_auto_merge().await;
    assert_eq!(active["intent"]["status"], "Active");
    assert_eq!(active["waiting_reason"], "Waiting for CI to finish");
    let now = unix_now();
    assert_eq!(auto_merge_pass(state, now).await, 1);
    assert_eq!(auto_merge_pass(state, now).await, 0);

    request.deliver(&[(1, REQUIRED_CHECK, None)]).await;
    assert_eq!(auto_merge_pass(state, now).await, 0);

    request
        .deliver(&[(1, REQUIRED_CHECK, Some("failure"))])
        .await;
    assert_eq!(auto_merge_pass(state, now).await, 1);
    let stopped = request.auto_merge().await;
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["intent"]["reason"], "ChecksFailed");

    request
        .deliver(&[
            (1, REQUIRED_CHECK, Some("failure")),
            (2, REQUIRED_CHECK, Some("success")),
        ])
        .await;
    let active = request.enable_auto_merge().await;
    assert_eq!(active["intent"]["status"], "Active");
    auto_merge_pass(state, unix_now() + 2).await;
    assert_eq!(request.auto_merge().await["intent"]["status"], "Fulfilled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_that_lands_while_its_auto_merge_is_being_checked_is_not_forgotten() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let state = &request.state;
    push_pass(state, unix_now()).await;
    request.enable_auto_merge().await;
    let now = unix_now();
    let requests = state.metadata.requests();
    let claim = || {
        requests.claim_due_request_auto_merges(ClaimDueRequestAutoMergesCommand {
            now_unix: now,
            lease_expires_at_unix: now + 600,
            limit: 8,
        })
    };
    let release = async |checking: ClaimedRequestAutoMerge| {
        let released =
            requests.release_request_auto_merge_claim(ReleaseRequestAutoMergeClaimCommand {
                intent_id: checking.intent.id,
                claim_token: checking.claim_token,
                next_attempt_at_unix: now + 5,
                last_error: None,
                now_unix: now,
            });
        assert!(released.await.unwrap());
    };

    release(claim().await.unwrap().remove(0)).await;
    assert!(claim().await.unwrap().is_empty());
    let due = requests.make_request_auto_merge_due(&request.request_id);
    due.await.unwrap();

    let checking = claim().await.unwrap().remove(0);
    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    assert!(claim().await.unwrap().is_empty());
    release(checking).await;
    assert_eq!(auto_merge_pass(state, now).await, 1);
    assert_eq!(request.auto_merge().await["intent"]["status"], "Fulfilled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disconnected_repository_cannot_pass_its_checks_and_gives_up_pushing() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let state = &request.state;
    uninstall_github(state, &request.fake).await;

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

fn parent_of(fake: &FakeGitHub, oid: &str) -> String {
    let args = ["rev-parse", &format!("{oid}^")];
    let output = run_git_output(Some(&fake.repository_path()), &args, "read a parent").unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stacked_carriers_descend_from_the_tested_parent_when_edits_overlap() {
    let bottom = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&bottom.state, &bottom.fake);
    let bottom_oid = bottom.tested().await;
    push_pass(state, unix_now()).await;
    let delete = scope_vcs::DeltaOp::Delete {
        path: ScopePath::parse("/secret/key.txt").unwrap(),
    };
    bottom
        .native
        .push("private", &owner(), &[delete], vec![])
        .await;
    let submitted = async |request: &OwnerRequest, contents: &str| {
        request.revise(contents).await;
        request.native.submit(&owner(), &request.request_id).await;
        request.tested().await
    };
    let middle = bottom.stacked("middle").await;
    let middle_oid = submitted(&middle, "middle\n").await;
    push_pass(state, unix_now()).await;
    let top = middle.stacked("top").await;
    let top_oid = submitted(&top, "top\n").await;

    middle.revise_files(&[("/later", b"later")]).await;
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&top.branch()), Some(top_oid.clone()));
    assert_eq!(parent_of(fake, &top_oid), middle_oid);
    assert_eq!(parent_of(fake, &middle_oid), bottom_oid);
    assert_eq!(
        github_file(fake, &top_oid, "request.txt").as_deref(),
        Some("top\n")
    );
    assert_eq!(github_file(fake, &top_oid, "secret/key.txt"), None);
    assert_eq!(github_file(fake, &top_oid, "later"), None);
    top.deliver(&[(1, REQUIRED_CHECK, Some("success"))]).await;
    assert_eq!(top.checks().await["outcome"], "clear");

    middle.revise_files(&[("/queued", b"queued")]).await;
    let queued = middle.tested().await;
    assert_ne!(fake.branch_head(&middle.branch()), Some(queued.clone()));
    bottom
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    merge(state, &bottom.request_id).ok().await;
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&bottom.branch()), None);
    assert_eq!(fake.branch_head(&middle.branch()), Some(queued));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visitors_hear_one_change_per_merge_and_no_private_ci_or_github_copy() {
    for view in ["private", "public"] {
        let (native, fake) = connected_native(&[REQUIRED_CHECK]).await;
        let request = OwnerRequest::start(native, fake, (view, owner()), "watched").await;
        let state = &request.state;
        request.revise("first\n").await;
        request.native.submit(&owner(), &request.request_id).await;
        request.settle().await;
        super::github_main_publication::set_publication(state, true)
            .ok()
            .await;
        push_pass(state, unix_now()).await;

        let mut maintainer = subscribe(state, Some(&owner())).await;
        let mut visitor = subscribe(state, None).await;
        let mut heard = async || {
            state.after_commit([AfterCommit::home_invalidated(
                &test_repo_incarnation(),
                None,
            )]);
            (
                events_before_home_update(&mut maintainer).await,
                events_before_home_update(&mut visitor).await,
            )
        };
        let readable = usize::from(view == "public");

        let superseded = request.deliver(&[(1, REQUIRED_CHECK, None)]).await;
        let (maintainer, visitor) = heard().await;
        assert_eq!(maintainer.len(), 1, "{view} CI: {maintainer:?}");
        assert_eq!(visitor.len(), readable, "{view} CI: {visitor:?}");
        assert!(
            visitor
                .iter()
                .all(|event| event.contains("RequestStateChanged")),
            "{visitor:?}"
        );

        request.revise("second\n").await;
        request.settle().await;
        push_pass(state, unix_now()).await;
        heard().await;
        deliver_check_run(state, GITHUB_REPOSITORY_ID, &superseded).await;
        let (maintainer, visitor) = heard().await;
        assert!(
            maintainer.concat().contains("request-checks-updated"),
            "{maintainer:?}"
        );
        assert_eq!(visitor.len(), readable, "{view} late CI: {visitor:?}");
        assert!(!visitor.concat().contains("request-"), "{visitor:?}");

        request
            .deliver(&[(2, REQUIRED_CHECK, Some("success"))])
            .await;
        heard().await;
        merge(state, &request.request_id).ok().await;
        let (maintainer, visitor) = heard().await;
        let merged = |events: &[String], reason| {
            let reason = format!(r#""reason":"{reason}""#);
            events
                .iter()
                .filter(|event| event.contains(&reason))
                .count()
        };
        assert_eq!(merged(&maintainer, "request-merged"), 1, "{maintainer:?}");
        assert_eq!(merged(&visitor, "repo-changed"), 1, "{visitor:?}");

        push_pass(state, unix_now()).await;
        let (maintainer, visitor) = heard().await;
        assert!(
            maintainer.concat().contains("github-connection-changed"),
            "{maintainer:?}"
        );
        assert!(
            !visitor.concat().contains("repo-changed") && (view == "public" || visitor.is_empty()),
            "{view} copy to GitHub: {visitor:?}"
        );
    }
}

async fn queue_check_deliveries(state: &AppState, name: &str, commits: &[String], count: usize) {
    for delivery in 0..count {
        let body = serde_json::json!({
            "action": "completed",
            "repository": { "id": GITHUB_REPOSITORY_ID },
            "check_run": { "id": 1, "head_sha": commits[delivery % commits.len()] },
        });
        let id = format!("{name}-{delivery}");
        queue_webhook(state, &id, "check_run", body, WEBHOOK_SECRET).await;
    }
}

async fn process_deliveries(state: &AppState, at_unix: u64) -> usize {
    let pass = github::webhook_deliveries::process_due_github_deliveries(state, || Ok(at_unix));
    let pass = tokio::time::timeout(std::time::Duration::from_secs(5), pass);
    pass.await.expect("the reads run at the same time").unwrap()
}

async fn wait_for_reads(fake: &FakeGitHub, count: usize) {
    while fake.check_run_reads.load(Ordering::SeqCst) < count {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

fn answer_together(fake: &FakeGitHub, count: usize) -> Arc<tokio::sync::Barrier> {
    let together = Arc::new(tokio::sync::Barrier::new(count));
    *fake.check_runs_answer_together.lock().unwrap() = Some(together.clone());
    together
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_of_deliveries_survives_a_restart_a_failed_read_and_a_rate_limit() {
    let first = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&first.state, &first.fake);
    let (native, author) = (first.native.clone(), ("private", owner()));
    let second = OwnerRequest::start(native, fake.clone(), author, "second").await;
    second.revise_files(&[("/second.txt", b"second\n")]).await;
    first.native.submit(&owner(), &second.request_id).await;
    let commits = [
        first.report(&[(1, REQUIRED_CHECK, Some("success"))]).await,
        second.report(&[(2, REQUIRED_CHECK, Some("success"))]).await,
    ];
    queue_check_deliveries(state, "burst", &commits, 6).await;
    let reads = || fake.check_run_reads.load(Ordering::SeqCst);
    let now = unix_now();

    answer_together(fake, 3);
    tokio::select! {
        _ = process_deliveries(state, now) => panic!("GitHub has not answered yet"),
        () = wait_for_reads(fake, 2) => {}
    }

    answer_together(fake, 2);
    let (after_lease, reset) = (now + 10 * 60, now + 20 * 60);
    *fake.check_runs_limited_until.lock().unwrap() = Some(reset);
    assert_eq!(process_deliveries(state, after_lease).await, 6);
    assert_eq!(process_deliveries(state, reset - 1).await, 0);
    assert_eq!(reads(), 4);
    assert_eq!(first.checks().await["outcome"], "pending");

    *fake.check_runs_limited_until.lock().unwrap() = None;
    *fake.unreadable_commit.lock().unwrap() = Some(commits[1].clone());
    fake.client_clock_unix.store(reset, Ordering::SeqCst);
    assert_eq!(process_deliveries(state, reset).await, 6);
    assert_eq!(reads(), 6);
    assert_eq!(first.checks().await["outcome"], "clear");
    assert_eq!(second.checks().await["outcome"], "pending");

    *fake.check_runs_answer_together.lock().unwrap() = None;
    *fake.unreadable_commit.lock().unwrap() = None;
    assert_eq!(process_deliveries(state, reset + 60 * 60).await, 3);
    assert_eq!(reads(), 7);
    assert_eq!(second.checks().await["outcome"], "clear");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_arrives_late_does_not_undo_a_newer_one() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let commit = [request.report(&[(1, REQUIRED_CHECK, None)]).await];
    let now = unix_now();
    queue_check_deliveries(state, "slow", &commit, 1).await;
    let slow_answer = answer_together(fake, 2);

    let newer = async {
        wait_for_reads(fake, 1).await;
        *fake.check_runs_answer_together.lock().unwrap() = None;
        request
            .report(&[(1, REQUIRED_CHECK, Some("success"))])
            .await;
        queue_check_deliveries(state, "newer", &commit, 1).await;
        assert_eq!(process_deliveries(state, now).await, 1);
        assert_eq!(request.checks().await["outcome"], "clear");
        slow_answer.wait().await;
    };
    let (processed, ()) = tokio::join!(process_deliveries(state, now), newer);
    assert_eq!(processed, 1);
    assert_eq!(fake.check_run_reads.load(Ordering::SeqCst), 2);
    assert_eq!(request.checks().await["outcome"], "clear");
}
