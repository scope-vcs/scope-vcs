use super::*;
use crate::after_commit::Wakeup;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use futures_util::FutureExt;
use scope_domain::requests::review_request_comment_body;

const REVIEW_COMMENT: &str = "@bot review";

pub(super) async fn opted_in_request() -> OwnerRequest {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    opt_in(&request.state).await;
    request
}

async fn opt_in(state: &AppState) {
    let repositories = state.metadata.repositories();
    repositories
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), true, unix_now())
        .await
        .unwrap();
    repositories
        .set_github_review_request_comment(TEST_REPO_ID, &test_owner_id(), REVIEW_COMMENT)
        .await
        .unwrap();
}

fn take_pull_request_wake(state: &AppState) -> bool {
    let wake = state.wakeups.get(Wakeup::GitHubPullRequests);
    wake.notified().now_or_never().is_some()
}

pub(super) async fn pull_request_pass(state: &AppState) -> usize {
    run_due_github_pull_requests(state, unix_now())
        .await
        .unwrap()
}

fn comments(fake: &FakeGitHub) -> Vec<(u64, String)> {
    fake.pulls.comments.lock().unwrap().clone()
}

fn review_request(head: &str) -> String {
    review_request_comment_body(REVIEW_COMMENT, head)
}

async fn close_request(request: &OwnerRequest) {
    let uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{}", request.request_id);
    request
        .state
        .delete(uri, &bearer_header())
        .expect_status(StatusCode::OK)
        .await;
}

async fn reopen_request(request: &OwnerRequest) {
    let uri = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/{}/reopen",
        request.request_id
    );
    request
        .state
        .post(uri, &bearer_header(), None)
        .expect_status(StatusCode::OK)
        .await;
}

async fn revise(request: &OwnerRequest, contents: &str) {
    request.revise(contents).await;
    push_pass(&request.state, unix_now()).await;
}

fn pull_request_delivery(request: &OwnerRequest, action: &str, state: &str) -> serde_json::Value {
    serde_json::json!({
        "action": action,
        "repository": { "id": GITHUB_REPOSITORY_ID },
        "sender": { "login": "octocat" },
        "pull_request": {
            "number": 1,
            "html_url": format!("https://github.com/{GITHUB_FULL_NAME}/pull/1"),
            "state": state,
            "head": { "ref": request.branch(), "repo": { "id": GITHUB_REPOSITORY_ID } },
            "base": { "ref": "main", "repo": { "id": GITHUB_REPOSITORY_ID } },
        },
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pushed_request_gets_a_pull_request_while_open_commented_once_per_head() {
    let request = opted_in_request().await;
    let (state, fake) = (&request.state, &request.fake);
    assert_eq!(pull_request_pass(state).await, 0);
    assert_eq!(
        request.checks().await["github_pull_request"],
        serde_json::Value::Null
    );

    push_pass(state, unix_now()).await;
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "opening"
    );
    assert_eq!(pull_request_pass(state).await, 1);
    let pull = fake.pulls.pull(1);
    assert_eq!(pull["head"]["ref"], request.branch());
    assert_eq!(pull["base"]["ref"], "main");
    assert_eq!(pull["draft"], false);
    assert_eq!(
        pull["title"],
        stored_request(state, &request.request_id).await.title
    );
    assert!(
        pull["body"].as_str().unwrap().contains(&format!(
            "/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/requests/{}",
            request.request_id
        )),
        "{pull}"
    );
    assert_eq!(
        comments(fake),
        vec![(1, review_request(&request.tested().await))]
    );
    let shown = request.checks().await["github_pull_request"].clone();
    assert_eq!(
        shown,
        serde_json::json!({
            "state": "open", "number": 1,
            "url": format!("https://github.com/{GITHUB_FULL_NAME}/pull/1"), "error": null,
        })
    );

    assert_eq!(pull_request_pass(state).await, 0);
    revise(&request, "revised work\n").await;
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
    assert_eq!(comments(fake).len(), 2);

    close_request(&request).await;
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "closed");

    reopen_request(&request).await;
    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 1);
    let recreated = fake.pulls.pull(2);
    assert_eq!(recreated["state"], "open");
    assert_eq!(recreated["head"]["ref"], request.branch());
    assert_eq!(
        comments(fake).last(),
        Some(&(2, review_request(&request.tested().await)))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submitting_an_already_pushed_request_wakes_the_job_that_opens_its_pull_request() {
    let (native, fake) = connected_native(&[REQUIRED_CHECK]).await;
    opt_in(&native.state).await;
    let request = OwnerRequest::start(native, fake, ("private", owner()), "checks").await;
    let (state, fake) = (&request.state, &request.fake);
    request.revise("request work\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(pull_request_pass(state).await, 0);
    take_pull_request_wake(state);

    request.native.submit(&owner(), &request.request_id).await;
    assert!(take_pull_request_wake(state));
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(pull_request_pass(state).await, 0);
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
    assert_eq!(fake.pulls.pull(1)["head"]["ref"], request.branch());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_on_github_wins_over_a_stale_opened_delivery_and_is_not_undone() {
    let request = opted_in_request().await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;

    fake.pulls.close_as(1, "octocat");
    for (action, payload_state) in [("closed", "closed"), ("opened", "open")] {
        let delivered = webhook(
            state,
            "pull_request",
            pull_request_delivery(&request, action, payload_state),
            WEBHOOK_SECRET,
        )
        .await;
        assert_eq!(delivered.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "closed_on_github"
    );

    revise(&request, "revised work\n").await;
    pull_request_pass(state).await;
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
    assert_eq!(fake.pulls.pull(1)["state"], "closed");
    assert_eq!(comments(fake).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_request_gets_no_pull_request_when_github_turned_public_before_the_webhook() {
    let request = opted_in_request().await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    for (_, repository) in fake.installation_repositories.lock().unwrap().iter_mut() {
        repository["private"] = false.into();
    }

    assert_eq!(pull_request_pass(state).await, 1);
    assert!(fake.pulls.pulls.lock().unwrap().is_empty());
    assert!(comments(fake).is_empty());
    let withheld = request.checks().await["github_pull_request"].clone();
    assert_eq!(withheld["state"], "failed");
    assert_eq!(
        withheld["error"],
        scope_domain::github::connection::PRIVATE_REQUESTS_WITHHELD_MESSAGE
    );
    assert_eq!(
        request.checks().await["private_request_on_public_github"],
        true
    );
}

async fn ready_to_merge() -> OwnerRequest {
    let request = opted_in_request().await;
    let state = &request.state;
    github_main_publication::set_publication(state, true)
        .ok()
        .await;
    push_pass(state, unix_now()).await;
    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_keeps_the_branch_of_a_carrier_being_adopted() {
    let request = ready_to_merge().await;
    let (state, fake) = (&request.state, &request.fake);
    let tested = request.tested().await;
    fake.pulls.open(&request.branch(), "main");
    let app = state.clone();
    let id = request.request_id.clone();
    *fake.pulls.before_lookup.lock().unwrap() = Some(Box::new(move || {
        Box::pin(async move {
            merge(&app, &id).ok().await;
        })
    }));

    pull_request_pass(state).await;
    assert_eq!(request.checks().await["github_pull_request"]["number"], 1);
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), Some(tested));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_recovers_a_carrier_left_by_an_expired_claim() {
    let request = ready_to_merge().await;
    let (state, fake) = (&request.state, &request.fake);
    let now = unix_now();
    let expires = now + 300;
    let claimed = state
        .metadata
        .requests()
        .claim_due_github_pull_requests("lost", now, expires, 1)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    fake.pulls.open(&request.branch(), "main");
    merge(state, &request.request_id).ok().await;

    run_due_github_pull_requests(state, expires).await.unwrap();
    assert_eq!(request.checks().await["github_pull_request"]["number"], 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    assert!(comments(fake).is_empty());
    push_pass(state, expires).await;
    assert_eq!(
        fake.branch_head(&request.branch()),
        Some(request.tested().await)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_branch_waits_for_a_successful_empty_carrier_lookup() {
    let request = ready_to_merge().await;
    let (state, fake) = (&request.state, &request.fake);
    let tested = request.tested().await;
    fake.pulls.forbidden.store(true, Ordering::SeqCst);
    pull_request_pass(state).await;
    merge(state, &request.request_id).ok().await;
    assert_eq!(pull_request_pass(state).await, 1);
    fake.pulls.forbidden.store(false, Ordering::SeqCst);
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head(&request.branch()), Some(tested));
    assert_eq!(pull_request_pass(state).await, 0);

    let later = unix_now() + 3600;
    run_due_github_pull_requests(state, later).await.unwrap();
    push_pass(state, later).await;
    assert!(fake.pulls.pulls.lock().unwrap().is_empty());
    assert_eq!(fake.branch_head(&request.branch()), None);
}
