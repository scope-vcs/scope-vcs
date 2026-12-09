use super::super::native_vcs::requests::KEY;
use super::{public_repositories::make_github_repository_public, *};
use scope_api_contract::routes::repo_request_checks_approve;
use scope_domain::requests::{GitHubTestedCommit, PRIVATE_CODE_CONFLICT_MESSAGE};
use scope_postgres::db::RebuildCheckCommitCommand;

mod landing;
mod stacks;

const PRIVATE_FILE: &str = "secret/key.txt";

fn private_content() -> String {
    String::from_utf8(KEY.to_vec()).unwrap()
}

async fn push_main_change(request: &OwnerRequest, path: &str, content: &str) {
    let bytes = content.as_bytes();
    let ops = [upsert(path, bytes)];
    request
        .native
        .push("private", &owner(), &ops, vec![upload(bytes)])
        .await;
    request.settle().await;
}

async fn approve(request: &OwnerRequest) -> Response {
    request.approve(&reader()).await
}

async fn approved_contribution(path: &str, content: &str) -> OwnerRequest {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    request.revise_files(&[(path, content.as_bytes())]).await;
    request
        .native
        .submit(&contributor(), &request.request_id)
        .await;
    request.settle().await;
    expect_json(approve(&request).await, StatusCode::OK).await;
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
    let evaluation = request.evaluation().await;
    let tested = evaluation.tested_oid.clone();
    assert_ne!(tested, head);
    let base = evaluation.check_commit_base.clone().unwrap();
    assert_eq!(base.canonical_main_oid, native_main_oid(state).await);

    expect_json(approve(&request).await, StatusCode::OK).await;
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
    let held = state
        .metadata
        .admin()
        .lock_repository_history_for_tests()
        .await
        .unwrap();
    let rebuilt = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        crate::vcs::github_export::tested_commit(
            state,
            &record,
            &views,
            (&stored, &evaluation.revision_id),
        ),
    )
    .await
    .expect("rebuilding a check commit must not wait on history tables");
    held.rollback().await.unwrap();
    assert_eq!(
        rebuilt.unwrap(),
        GitHubTestedCommit::CheckCommit {
            oid: tested.clone(),
            base: base.clone(),
        }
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
    assert_eq!(contributor_view["checks"][0]["conclusion"], "success");
    let request_view = expect_json(
        api_request(
            router(state.clone()),
            "GET",
            &scope_api_contract::routes::repo_request(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                &request.request_id,
            ),
            Some(&public),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    for view in [&contributor_view, &request_view] {
        for private_oid in [&tested, &base.canonical_main_oid] {
            assert!(!view.to_string().contains(private_oid.as_str()), "{view}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contribution_that_conflicts_with_private_code_reports_it_and_pushes_nothing() {
    let request = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&request.state, &request.fake);
    let cloned = request
        .native
        .sync("public", &contributor(), false)
        .await
        .frontier;
    push_main_change(&request, "/README.md", "maintainer line\n").await;
    request
        .revise_on(cloned, &[("/README.md", b"contributor line\n")])
        .await;
    request
        .native
        .submit(&contributor(), &request.request_id)
        .await;
    request.settle().await;

    let view = checks(state, &request.request_id, &reader()).await;
    assert_eq!(view["state"], "configuration-error");
    assert_eq!(view["message"], PRIVATE_CODE_CONFLICT_MESSAGE);
    assert_eq!(view["can_approve"], false);
    assert_eq!(view["github_push"], serde_json::Value::Null);
    assert_eq!(view["mergeability"]["status"], "NeedsMainUpdate");
    assert_eq!(approve(&request).await.status(), StatusCode::CONFLICT);
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&request.branch()), None);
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

    let confirmed = api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/github/public-confirmation",
        Some(&bearer_header()),
        None,
    )
    .await;
    expect_json(confirmed, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn green_checks_on_an_older_private_main_do_not_clear_the_merge() {
    let request = approved_contribution("/request.txt", "contribution\n").await;
    let (state, fake) = (&request.state, &request.fake);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let old = request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    let member = reader();
    assert_eq!(
        checks(state, &request.request_id, &member).await["mergeability"]["status"],
        "Ready"
    );

    push_main_change(&request, "/secret/key.txt", "new private code\n").await;

    let refused = request.merge().await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let renewed = request.tested().await;
    assert_ne!(renewed, old);
    assert_eq!(
        checks(state, &request.request_id, &member).await["mergeability"]["status"],
        "ChecksPending"
    );
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&request.branch()), Some(renewed.clone()));
    assert_eq!(file_at(fake, &renewed, PRIVATE_FILE), "new private code\n");
    assert_eq!(file_at(fake, &renewed, "request.txt"), "contribution\n");

    request
        .deliver(&[(2, REQUIRED_CHECK, Some("failure"))])
        .await;
    assert_eq!(
        checks(state, &request.request_id, &member).await["mergeability"]["status"],
        "ChecksFailed"
    );
    request
        .deliver(&[
            (2, REQUIRED_CHECK, Some("failure")),
            (3, REQUIRED_CHECK, Some("success")),
        ])
        .await;
    assert_eq!(
        checks(state, &request.request_id, &member).await["mergeability"]["status"],
        "Ready"
    );
    expect_json(request.merge().await, StatusCode::OK).await;
    assert_eq!(
        request.native.main_file("/request.txt").await.as_deref(),
        Some(b"contribution\n".as_slice())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_renewal_onto_the_same_private_main_queues_no_second_push() {
    let request = approved_contribution("/request.txt", "contribution\n").await;
    let (state, fake) = (&request.state, &request.fake);
    let old = request.evaluation().await;
    push_main_change(&request, "/secret/key.txt", "new private code\n").await;
    crate::use_cases::request_checks::reconcile_request_checks_once(state, &mut Default::default())
        .await
        .unwrap();
    checks(state, &request.request_id, &reader()).await;
    let renewed = request.evaluation().await;
    assert_ne!(renewed.tested_oid, old.tested_oid);
    let requests = state.metadata.requests();
    assert!(
        requests
            .requests_testing_github_commit(TEST_REPO_ID, &old.tested_oid)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        requests
            .current_github_evaluations_testing(TEST_REPO_ID, &old.tested_oid)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        requests
            .current_github_evaluations_testing(TEST_REPO_ID, &renewed.tested_oid)
            .await
            .unwrap(),
        std::slice::from_ref(&renewed)
    );
    assert!(
        requests
            .github_commit_is_watched(TEST_REPO_ID, &old.tested_oid)
            .await
            .unwrap()
    );
    let candidates = requests
        .github_check_refresh_candidates(unix_now() + 1_000, 20)
        .await
        .unwrap();
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.commit.commit_oid != old.tested_oid)
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.request_id == request.request_id
                && candidate.commit.commit_oid == renewed.tested_oid)
    );

    let late = requests
        .rebuild_request_check_commit(RebuildCheckCommitCommand {
            expected_canonical_main_oid: requests
                .request_check_results(TEST_REPO_ID, std::slice::from_ref(&renewed))
                .await
                .unwrap()
                .canonical_main_oid,
            repository_incarnation: state
                .metadata
                .repositories()
                .repository_record(TEST_REPO_ID)
                .await
                .unwrap()
                .unwrap()
                .incarnation(),
            request_id: request.request_id.clone(),
            head_oid: request.head(),
            expected_evaluation_id: old.id,
            replaced_tested_oid: old.tested_oid,
            tested: GitHubTestedCommit::CheckCommit {
                oid: renewed.tested_oid.clone(),
                base: renewed.check_commit_base.clone().unwrap(),
            },
            now_unix: unix_now(),
        })
        .await
        .unwrap();
    assert!(late.is_none());
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(renewed.tested_oid)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contribution_that_new_private_main_conflicts_with_reports_it() {
    let request = approved_contribution("/README.md", "contributor line\n").await;
    let (state, fake) = (&request.state, &request.fake);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let old = request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;

    push_main_change(&request, "/README.md", "maintainer line\n").await;

    crate::use_cases::request_checks::reconcile_request_checks_once(state, &mut Default::default())
        .await
        .unwrap();
    let view = checks(state, &request.request_id, &reader()).await;
    assert_eq!(view["state"], "configuration-error");
    assert_eq!(view["message"], PRIVATE_CODE_CONFLICT_MESSAGE);
    assert_eq!(view["mergeability"]["status"], "NeedsMainUpdate");
    assert_eq!(request.merge().await.status(), StatusCode::CONFLICT);
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&request.branch()), Some(old));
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
            "UPDATE scope_request_check_evaluations SET changes_github_workflows = NULL",
        )
        .await
        .unwrap();
    assert_eq!(
        checks(state, request_id, &member).await["changes_github_workflows"],
        true
    );
    assert_eq!(evaluation().await.changes_github_workflows, None);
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
    let contributor_view = checks(state, request_id, &public).await;
    assert_eq!(contributor_view["can_approve"], false);
    assert_eq!(contributor_view["changes_github_workflows"], false);

    let approved = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, request_id),
            Some(&member),
            Some(&serde_json::json!({ "expected_head_oid": head }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(approved["state"], "started");
    assert_eq!(approved["github_push"]["state"], "sending");
    assert_eq!(approved["can_approve"], false);
    assert_eq!(approved["changes_github_workflows"], true);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let tested = evaluation().await.tested_oid;
    assert_ne!(tested, head);
    assert_eq!(fake.branch_head(&branch), Some(tested));

    expect_json(
        api_request(
            router(state.clone()),
            "DELETE",
            &scope_api_contract::routes::repo_request(TEST_REPO_OWNER, TEST_REPO_NAME, request_id),
            Some(&public),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head(&branch), None);
}
