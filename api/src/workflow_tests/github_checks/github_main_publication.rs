use super::super::{
    fake_github::{
        INSTALLATION_ID, InstallationState, WEBHOOK_SECRET, github_api, github_json, webhook,
    },
    native_vcs::{upload, upsert},
};
use super::carrier_pull_requests::{opted_in_request, pull_request_pass};
use super::*;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use scope_domain::{
    github::connection::MAIN_WITHHELD_MESSAGE,
    requests::{GITHUB_MAIN_DIVERGED_MESSAGE, GITHUB_MERGE_PENDING_MESSAGE},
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

async fn merged_carrier() -> OwnerRequest {
    let request = opted_in_request().await;
    let (state, fake) = (&request.state, &request.fake);
    expect_json(set_publication(state, true).await, StatusCode::OK).await;
    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 1);
    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    expect_json(merge(state, &request.request_id).await, StatusCode::OK).await;
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_carrier_closes_once_scope_main_reaches_github_without_its_head() {
    let request = merged_carrier().await;
    let (state, fake) = (&request.state, &request.fake);
    let tested = request.tested().await;
    assert!(
        state
            .metadata
            .requests()
            .requeue_github_pull_request(GITHUB_REPOSITORY_ID, &request.request_id, unix_now())
            .await
            .unwrap()
    );
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    assert_eq!(
        request.checks().await["github_pull_request"]["error"],
        GITHUB_MERGE_PENDING_MESSAGE
    );
    assert_eq!(fake.branch_head(&request.branch()), Some(tested.clone()));

    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), Some(tested));
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "closed");
    let shown = request.checks().await["github_pull_request"].clone();
    assert_eq!(shown["state"], "closed");
    assert_eq!(shown["error"], serde_json::Value::Null);

    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_carrier_whose_head_github_main_contains_waits_for_github_to_merge_it() {
    let request = merged_carrier().await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let github = fake.repository_path();
    let github = github.to_str().unwrap();
    let elsewhere = temp_git_repo("github-main-publication-carrier");
    run_git(
        Some(&elsewhere),
        &["fetch", github, "main"],
        "fetch GitHub main",
    )
    .unwrap();
    run_git(
        Some(&elsewhere),
        &["reset", "--hard", "FETCH_HEAD"],
        "use GitHub main",
    )
    .unwrap();
    fs::write(elsewhere.join("README.md"), "pushed on GitHub\n").unwrap();
    run_git(Some(&elsewhere), &["add", "-A"], "stage GitHub change").unwrap();
    commit_all(&elsewhere, "pushed on GitHub");
    let branch = format!("+HEAD:refs/heads/{}", request.branch());
    let refspecs = ["HEAD:refs/heads/main", branch.as_str()];
    let push = [&["push", github][..], &refspecs[..]].concat();
    run_git(
        Some(&elsewhere),
        &push,
        "push to GitHub main and the request branch",
    )
    .unwrap();
    let pushed = git_head_oid(&elsewhere);

    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    assert_eq!(fake.branch_head(&request.branch()), Some(pushed.clone()));
    let waiting = request.checks().await["github_pull_request"].clone();
    assert_eq!(waiting["state"], "open");
    assert_eq!(waiting["error"], GITHUB_MERGE_PENDING_MESSAGE);

    {
        let mut pulls = fake.pulls.pulls.lock().unwrap();
        pulls[0]["state"] = "closed".into();
        pulls[0]["merged"] = true.into();
        pulls[0]["merge_commit_sha"] = pushed.into();
    }
    let later = unix_now() + LATER;
    assert_eq!(run_due_github_pull_requests(state, later).await.unwrap(), 1);
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "merged"
    );
    push_pass(state, later).await;
    assert_eq!(fake.branch_head(&request.branch()), None);
}
