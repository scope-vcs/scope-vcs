use super::super::{
    fake_github::{
        INSTALLATION_ID, InstallationState, WEBHOOK_SECRET, github_api, github_json, webhook,
    },
    native_vcs::{upload, upsert},
};
use super::*;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use scope_api_contract::routes::repo_request_merge;
use scope_domain::{
    github::connection::MAIN_WITHHELD_MESSAGE, requests::GITHUB_MAIN_DIVERGED_MESSAGE,
};

const LATER: u64 = 24 * 60 * 60;

struct ScopeMain {
    native: Native,
    state: AppState,
    fake: Arc<FakeGitHub>,
}

async fn scope_main() -> ScopeMain {
    let (native, fake) = connected_native(&[]).await;
    ScopeMain {
        state: native.state.clone(),
        native,
        fake,
    }
}

impl ScopeMain {
    async fn push(&self, content: &str) -> String {
        let bytes = content.as_bytes();
        let ops = [upsert("/README.md", bytes)];
        self.native
            .push("private", &owner(), &ops, vec![upload(bytes)])
            .await;
        native_main_oid(&self.state).await
    }

    fn github_readme(&self) -> Option<String> {
        github_file(&self.fake, "refs/heads/main", "README.md")
    }
}

pub(super) async fn set_publication(state: &AppState, enabled: bool) -> Response {
    github_api(
        state,
        "PUT",
        "/main-publication",
        &bearer_header(),
        Some(serde_json::json!({ "enabled": enabled })),
    )
    .await
}

async fn publication(state: &AppState) -> serde_json::Value {
    github_json(state, "GET", "").await["connection"]["main_publication"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_authorized_main_push_reaches_github_main_only_while_publishing_is_on() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    assert_eq!(
        publication(state).await,
        serde_json::json!({ "enabled": false, "latest": null })
    );

    main.push("before publishing\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head("main"), None);

    let enabled = expect_json(set_publication(state, true).await, StatusCode::OK).await;
    assert_eq!(enabled["connection"]["main_publication"]["enabled"], true);
    let published = main.push("published\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(main.github_readme().as_deref(), Some("published\n"));
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "succeeded");
    assert_eq!(latest["commit_oid"], published);
    assert_eq!(latest["error"], serde_json::Value::Null);

    expect_json(set_publication(state, false).await, StatusCode::OK).await;
    main.push("after publishing\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(main.github_readme().as_deref(), Some("published\n"));

    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(main.github_readme().as_deref(), Some("after publishing\n"));
    fake.installation_states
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
    assert_eq!(publication(state).await["enabled"], false);
    main.push("while disconnected\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(main.github_readme().as_deref(), Some("after publishing\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_publishing_on_publishes_the_current_main() {
    let main = scope_main().await;
    let state = &main.state;
    let head = main.push("before publishing\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);

    let enabled = expect_json(set_publication(state, true).await, StatusCode::OK).await;
    assert_eq!(
        enabled["connection"]["main_publication"]["latest"]["state"],
        "queued"
    );
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(main.github_readme().as_deref(), Some("before publishing\n"));
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "succeeded");
    assert_eq!(latest["commit_oid"], head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_main_job_that_scope_main_has_moved_past_is_dropped_without_pushing() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "UPDATE scope_github_pushes SET target_oid = '{}'",
            "b".repeat(40)
        ))
        .await
        .unwrap();

    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head("main"), None);
    assert_eq!(publication(state).await["latest"], serde_json::Value::Null);
    assert_eq!(push_pass(state, unix_now() + LATER).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_goes_to_the_github_repository_the_connection_names_now() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    fake.create_repository("octo/renamed");
    for (_, repository) in fake.installation_repositories.lock().unwrap().iter_mut() {
        repository["full_name"] = serde_json::json!("octo/renamed");
    }

    main.push("after the rename\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let renamed = fake.branch_head_of("octo/renamed", "main").unwrap();
    assert_eq!(
        github_file_at(
            &fake.repository_path_of("octo/renamed"),
            &renamed,
            "README.md"
        )
        .as_deref(),
        Some("after the rename\n")
    );
    assert_ne!(
        fake.branch_head("main"),
        fake.branch_head_of("octo/renamed", "main")
    );

    fake.installation_repositories.lock().unwrap().clear();
    main.push("after the repository left the installation\n")
        .await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    assert_eq!(
        latest["error"],
        "The Scope GitHub App can no longer reach this GitHub repository."
    );
    assert_eq!(push_pass(state, unix_now() + LATER).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_publishes_the_new_main_and_deleting_the_repository_keeps_it_on_github() {
    let request = owner_request(&[]).await;
    let (state, fake) = (&request.state, &request.fake);
    assert_eq!(push_pass(state, unix_now()).await, 1);
    expect_json(set_publication(state, true).await, StatusCode::OK).await;

    let merged = api_request(
        router(state.clone()),
        "POST",
        &repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id),
        Some(&bearer_header()),
        None,
    )
    .await;
    expect_json(merged, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 2);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "succeeded");
    assert_eq!(latest["commit_oid"], native_main_oid(state).await);
    let main_oid = fake.branch_head("main").unwrap();
    assert_eq!(
        github_file(fake, &main_oid, "request.txt").as_deref(),
        Some("request work\n")
    );
    assert_eq!(fake.branch_head(&request.branch()), None);

    let deleted = api_request(
        router(state.clone()),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head("main"), Some(main_oid));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_main_with_commits_scope_lacks_is_never_forced_and_gives_up_at_once() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    let elsewhere = temp_git_repo("github-main-publication-elsewhere");
    fs::write(elsewhere.join("README.md"), "only on GitHub\n").unwrap();
    run_git(Some(&elsewhere), &["add", "-A"], "stage GitHub-only change").unwrap();
    commit_all(&elsewhere, "only on GitHub");
    run_git(
        Some(&elsewhere),
        &[
            "push",
            fake.repository_path().to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
        "seed GitHub main",
    )
    .unwrap();
    let github_only = git_head_oid(&elsewhere);

    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    let scope_head = main.push("only on Scope\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head("main"), Some(github_only.clone()));
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    assert_eq!(latest["commit_oid"], scope_head);
    assert_eq!(latest["error"], GITHUB_MAIN_DIVERGED_MESSAGE);
    assert_eq!(push_pass(state, unix_now() + LATER).await, 0);
    assert_eq!(fake.branch_head("main"), Some(github_only));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protected_main_gives_up_at_once_with_githubs_answer() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    fake.refuse_pushes("GH006: Protected branch update failed for refs/heads/main.");
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    main.push("protected\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    let error = latest["error"].as_str().unwrap();
    assert!(error.starts_with("GitHub refused the push"), "{error}");
    assert!(
        error.contains("GH006: Protected branch update failed"),
        "{error}"
    );
    assert_eq!(push_pass(state, unix_now() + LATER).await, 0);
    assert_eq!(fake.branch_head("main"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_is_not_published_to_a_github_repository_that_became_public_unconfirmed() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    for (_, repository) in fake.installation_repositories.lock().unwrap().iter_mut() {
        repository["private"] = serde_json::json!(false);
    }
    main.push("would be public\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head("main"), None);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    assert_eq!(latest["error"], MAIN_WITHHELD_MESSAGE);
    assert_eq!(publication(state).await["enabled"], false);

    let refused = expect_json(set_publication(state, true).await, StatusCode::CONFLICT).await;
    assert_eq!(refused["message"], MAIN_WITHHELD_MESSAGE);
}

async fn merged_with_published_main() -> (OwnerRequest, String, String) {
    let request = owner_request(&[]).await;
    let (state, fake) = (&request.state, &request.fake);
    state
        .metadata
        .repositories()
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), true, unix_now())
        .await
        .unwrap();
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 2);
    assert_eq!(
        run_due_github_pull_requests(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    let tested = request.tested().await;

    let merged = api_request(
        router(state.clone()),
        "POST",
        &repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id),
        Some(&bearer_header()),
        None,
    )
    .await;
    expect_json(merged, StatusCode::OK).await;
    assert!(push_pass(state, unix_now()).await >= 1);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "succeeded");
    assert_eq!(latest["commit_oid"], native_main_oid(state).await);
    let main_oid = fake.branch_head("main").unwrap();
    assert_eq!(
        github_file(fake, &main_oid, "request.txt").as_deref(),
        Some("request work\n")
    );
    (request, tested, main_oid)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_published_main_keeps_the_carrier_branch_until_github_records_the_merge() {
    let (request, tested, main_oid) = merged_with_published_main().await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    assert_eq!(
        run_due_github_pull_requests(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert!(branch_push_is_latest(&request).await);
    assert_eq!(fake.branch_head(&request.branch()), Some(tested.clone()));
    assert_eq!(fake.pulls.pull(1)["state"], "open");

    for day in 1..=5 {
        assert_eq!(
            run_due_github_pull_requests(state, unix_now() + day * LATER)
                .await
                .unwrap(),
            1,
            "{day}"
        );
    }
    assert_eq!(fake.branch_head(&request.branch()), Some(tested.clone()));

    fake.pulls.merge_as(1, "octocat", &tested, &main_oid);
    assert_eq!(
        run_due_github_pull_requests(state, unix_now() + 6 * LATER)
            .await
            .unwrap(),
        1
    );
    push_pass(state, unix_now() + 6 * LATER).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
}

fn commit_on_github(fake: &FakeGitHub, label: &str, onto: &str, branches: &[&str]) -> String {
    let work = temp_git_repo(label);
    let github = fake.repository_path();
    let github = github.to_str().unwrap();
    run_git(
        Some(&work),
        &["fetch", "--quiet", github, &format!("refs/heads/{onto}")],
        "fetch a GitHub branch",
    )
    .unwrap();
    run_git(
        Some(&work),
        &["checkout", "--quiet", "--detach", "FETCH_HEAD"],
        "check out a GitHub branch",
    )
    .unwrap();
    fs::write(work.join("github-only.txt"), "pushed straight to GitHub\n").unwrap();
    run_git(Some(&work), &["add", "-A"], "stage a GitHub-only change").unwrap();
    commit_all(&work, "pushed straight to GitHub");
    for branch in branches {
        run_git(
            Some(&work),
            &[
                "push",
                "--quiet",
                "--force",
                github,
                &format!("HEAD:refs/heads/{branch}"),
            ],
            "push to GitHub",
        )
        .unwrap();
    }
    git_head_oid(&work)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carrier_whose_head_moved_off_github_main_after_the_merge_is_closed() {
    let (request, ..) = merged_with_published_main().await;
    let (state, fake) = (&request.state, &request.fake);
    commit_on_github(
        fake,
        "github-main-publication-moved-head-elsewhere",
        &request.branch(),
        &[&request.branch()],
    );

    push_pass(state, unix_now()).await;
    assert_eq!(
        run_due_github_pull_requests(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert_eq!(fake.pulls.pull(1)["state"], "closed");
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carrier_whose_head_github_main_contains_waits_though_scope_lacks_it() {
    let (request, ..) = merged_with_published_main().await;
    let (state, fake) = (&request.state, &request.fake);
    let github_only = commit_on_github(
        fake,
        "github-main-publication-github-only-elsewhere",
        "main",
        &[&request.branch(), "main"],
    );

    push_pass(state, unix_now()).await;
    assert_eq!(
        run_due_github_pull_requests(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), Some(github_only));
}

async fn branch_push_is_latest(request: &OwnerRequest) -> bool {
    request
        .state
        .metadata
        .requests()
        .github_head_delivered_at(&request.request_id, &request.head())
        .await
        .unwrap()
        .is_some()
}
