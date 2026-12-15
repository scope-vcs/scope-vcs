use super::super::native_vcs::requests::KEY;
use super::*;
use scope_api_contract::routes::repo_request_checks_approve;
use scope_domain::requests::{GitHubTestedCommit, PRIVATE_CODE_CONFLICT_MESSAGE};

const PRIVATE_FILE: &str = "secret/key.txt";

fn make_github_repository_public(fake: &FakeGitHub) {
    let mut public = github_repository(GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME);
    public["private"] = serde_json::json!(false);
    *fake.installation_repositories.lock().unwrap() = vec![(INSTALLATION_ID, public)];
}

fn private_content() -> String {
    String::from_utf8(KEY.to_vec()).unwrap()
}

fn approve(request: &OwnerRequest) -> Call {
    request.approve(&reader())
}

async fn approved_contribution(path: &str, content: &str) -> OwnerRequest {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    request.revise_files(&[(path, content.as_bytes())]).await;
    request
        .native
        .submit(&contributor(), &request.request_id)
        .await;
    request.settle().await;
    approve(&request).ok().await;
    request
}

fn file_at(fake: &FakeGitHub, oid: &str, path: &str) -> String {
    github_file(fake, oid, path).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_public_contribution_is_tested_merged_onto_private_main() {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let opened = request.native.open("public", &contributor()).await;
    assert!(
        opened
            .zones
            .iter()
            .all(|zone| zone.zone.as_str() == "public")
    );
    request
        .native
        .submit(&contributor(), &request.request_id)
        .await;
    let head = request.head();

    assert_eq!(push_pass(state, unix_now()).await, 0);
    let awaiting = request.evaluation().await;
    assert_eq!(
        awaiting.state,
        scope_domain::requests::RequestCheckEvaluationState::AwaitingApproval
    );
    assert_eq!(awaiting.tested_oid, head);
    assert!(awaiting.check_commit_base.is_none());

    approve(&request).ok().await;
    let evaluation = request.evaluation().await;
    let tested = evaluation.tested_oid.clone();
    assert_ne!(tested, head);
    let base = evaluation.check_commit_base.clone().unwrap();
    assert_eq!(base.canonical_main_oid, native_main_oid(state).await);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), Some(tested.clone()));
    assert_eq!(file_at(fake, &tested, PRIVATE_FILE), private_content());
    assert_eq!(file_at(fake, &tested, "request.txt"), "contribution\n");

    let record = state
        .metadata
        .repositories()
        .repository_record(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    let views = state
        .metadata
        .repositories()
        .current_repository_views(TEST_REPO_ID)
        .await
        .unwrap();
    let stored = request.stored().await;
    let rebuilt = crate::vcs::github_export::tested_commit(
        state,
        &record,
        &views,
        (&stored, &evaluation.revision_id),
    )
    .await;
    assert_eq!(
        rebuilt.unwrap(),
        GitHubTestedCommit::CheckCommit {
            oid: tested.clone(),
            base: base.clone(),
        }
    );

    let owner_push = async |path: &str, contents: &[u8]| {
        let native = &request.native;
        native
            .push_files("private", &owner(), &[(path, contents)])
            .await;
        request.current_evaluation().await
    };
    let renewed = owner_push("/secret/two.txt", b"private two\n").await;
    let renewed_tested = renewed.tested_oid;
    assert_ne!(renewed_tested, tested);
    let renewed_base = renewed.check_commit_base.unwrap().canonical_main_oid;
    assert_eq!(renewed_base, native_main_oid(state).await);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(renewed_tested.clone())
    );

    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    let maintainer_view = checks(state, &request.request_id, &reader()).await;
    assert_eq!(maintainer_view["mergeability"]["status"], "Ready");
    assert_eq!(maintainer_view["checks"][0]["conclusion"], "success");

    let public = contributor();
    let contributor_view = checks(state, &request.request_id, &public).await;
    assert_eq!(contributor_view["head_oid"], head);
    assert_eq!(contributor_view["outcome"], "clear");
    assert_eq!(contributor_view["checks"], serde_json::json!([]));
    let route = scope_api_contract::routes::repo_request(
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &request.request_id,
    );
    let request_view = state.get(route, &public).ok().await;
    for view in [&contributor_view, &request_view] {
        for private_oid in [
            &tested,
            &base.canonical_main_oid,
            &renewed_tested,
            &renewed_base,
        ] {
            assert!(!view.to_string().contains(private_oid.as_str()), "{view}");
        }
    }

    let conflict = owner_push("/request.txt", b"owner\n").await;
    let conflict = conflict.message.as_deref();
    assert_eq!(conflict, Some(PRIVATE_CODE_CONFLICT_MESSAGE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_commit_is_private_code_and_waits_for_a_public_repository_to_be_confirmed() {
    let request = approved_contribution("/request.txt", "contribution\n").await;
    let (state, fake) = (&request.state, &request.fake);
    make_github_repository_public(fake);

    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), None);
    let held = checks(state, &request.request_id, &reader()).await;
    assert_eq!(held["github_push"]["state"], "failed");
    assert_eq!(held["mergeability"]["status"], "ChecksConfigurationError");
    assert_eq!(
        held["message"],
        scope_domain::github::connection::PRIVATE_REQUESTS_WITHHELD_MESSAGE
    );

    let confirmation = "/v1/repos/owner/repo/github/public-confirmation";
    state.post(confirmation, &bearer_header(), None).ok().await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );
    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    let public_contributor_view = checks(state, &request.request_id, &contributor()).await;
    assert_eq!(
        public_contributor_view["checks"][0]["conclusion"],
        "success"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contributors_push_reaches_github_only_after_a_maintainer_approves() {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let (member, public) = (reader(), contributor());
    let head = request
        .revise_files(&[("/.github/workflows/ci.yml", b"on: push\n")])
        .await;
    request.native.submit(&public, &request.request_id).await;
    request.settle().await;
    let branch = request.branch();
    let request_id = request.request_id.as_str();
    let evaluation = async || {
        state
            .metadata
            .requests()
            .request_check_evaluation(request_id, &head)
            .await
            .unwrap()
            .unwrap()
    };

    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&branch), None);
    let waiting = checks(state, request_id, &member).await;
    assert_eq!(waiting["state"], "awaiting-approval");
    assert_eq!(waiting["can_approve"], true);
    assert_eq!(waiting["github_push"]["state"], "awaiting_approval");
    assert_eq!(waiting["changes_github_workflows"], true);
    assert_eq!(evaluation().await.changes_github_workflows, Some(true));
    state
        .metadata
        .admin()
        .execute_for_tests(
            "UPDATE scope_request_check_evaluations SET changes_github_workflows = NULL, changes_build_scripts = NULL",
        )
        .await
        .unwrap();
    let member_null_view = checks(state, request_id, &member).await;
    assert_eq!(member_null_view["changes_github_workflows"], true);
    assert_eq!(member_null_view["changes_build_scripts"], true);
    assert_eq!(evaluation().await.changes_github_workflows, None);
    assert_eq!(evaluation().await.changes_build_scripts, None);
    assert_eq!(
        crate::use_cases::request_checks::reconcile_request_checks_once(
            state,
            &mut Default::default()
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(evaluation().await.changes_github_workflows, Some(true));
    assert_eq!(evaluation().await.changes_build_scripts, Some(false));
    let contributor_view = checks(state, request_id, &public).await;
    assert_eq!(contributor_view["can_approve"], false);
    assert_eq!(contributor_view["changes_github_workflows"], false);

    let route = repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
    let body = serde_json::json!({ "expected_head_oid": head });
    let approved = state.post(route, &member, body).ok().await;
    assert_eq!(approved["state"], "started");
    assert_eq!(approved["github_push"]["state"], "sending");
    assert_eq!(approved["can_approve"], false);
    assert_eq!(approved["changes_github_workflows"], true);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let tested = evaluation().await.tested_oid;
    assert_ne!(tested, head);
    assert_eq!(fake.branch_head(&branch), Some(tested));

    let route =
        scope_api_contract::routes::repo_request(TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
    state.delete(route, &public).ok().await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&branch), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unapproved_private_conflict_is_deferred_and_queue_triage_surfaces_build_scripts() {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let (member, public) = (reader(), contributor());
    let head = request
        .revise_files(&[
            ("/request.txt", b"contribution\n"),
            ("/build.rs", b"fn main() {}\n"),
        ])
        .await;
    request.native.submit(&public, &request.request_id).await;
    request.settle().await;
    request
        .native
        .push_files("private", &owner(), &[("/request.txt", b"owner private\n")])
        .await;
    request.settle().await;

    let waiting_contributor = checks(state, &request.request_id, &public).await;
    assert_eq!(waiting_contributor["state"], "awaiting-approval");
    assert_eq!(waiting_contributor["message"], serde_json::Value::Null);
    assert_eq!(waiting_contributor["checks"], serde_json::json!([]));
    assert_eq!(waiting_contributor["changes_build_scripts"], false);

    let waiting_member = checks(state, &request.request_id, &member).await;
    assert_eq!(waiting_member["state"], "awaiting-approval");
    assert_eq!(waiting_member["can_approve"], true);
    assert_eq!(waiting_member["changes_build_scripts"], true);
    assert_eq!(waiting_member["changes_github_workflows"], false);
    assert_eq!(waiting_member["message"], serde_json::Value::Null);

    let queue_route = "/v1/repos/owner/repo/requests/queue?section=unclaimed";
    let member_queue = state.get(queue_route, &member).ok().await;
    let row = member_queue["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["request"]["id"] == request.request_id)
        .unwrap();
    assert_eq!(row["check_triage"]["can_approve"], true);
    assert_eq!(row["check_triage"]["changes_build_scripts"], true);
    assert_eq!(row["check_triage"]["changes_github_workflows"], false);

    let contributor_queue = state
        .get(
            "/v1/repos/owner/repo/requests/queue?section=active",
            &public,
        )
        .ok()
        .await;
    let public_row = contributor_queue["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["request"]["id"] == request.request_id)
        .unwrap();
    assert!(public_row["check_triage"].is_null());

    let route = repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id);
    let stale_body = serde_json::json!({ "expected_head_oid": "0".repeat(40) });
    state
        .post(&route, &member, stale_body)
        .expect(StatusCode::CONFLICT)
        .await;
    assert_eq!(push_pass(state, unix_now()).await, 0);

    let body = serde_json::json!({ "expected_head_oid": head });
    let conflicted = state.post(&route, &member, body).ok().await;
    assert_eq!(conflicted["state"], "configuration-error");
    assert_eq!(conflicted["message"], PRIVATE_CODE_CONFLICT_MESSAGE);
    assert_eq!(conflicted["changes_build_scripts"], true);
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&request.branch()), None);

    state
        .metadata
        .admin()
        .execute_for_tests(
            "UPDATE scope_github_connections
             SET github_repository_id = github_repository_id + 1,
                 github_visibility = 'PublicAcknowledged'",
        )
        .await
        .unwrap();
    let after_reconnect = checks(state, &request.request_id, &public).await;
    assert_eq!(after_reconnect["checks"], serde_json::json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approving_after_github_disconnect_is_rejected_without_starting_checks() {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let (member, public) = (reader(), contributor());
    request.native.submit(&public, &request.request_id).await;
    request.settle().await;
    let head = request.head();

    uninstall_github(state, fake).await;

    let route = repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id);
    let body = serde_json::json!({ "expected_head_oid": head });
    state
        .post(&route, &member, body)
        .expect(StatusCode::CONFLICT)
        .await;
    assert_eq!(
        request.evaluation().await.state,
        scope_domain::requests::RequestCheckEvaluationState::AwaitingApproval
    );
}
