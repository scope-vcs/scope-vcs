use super::*;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use scope_domain::requests::review_request_comment_body;

const REVIEW_COMMENT: &str = "@bot review";

pub(super) async fn opted_in_request() -> OwnerRequest {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let repositories = request.state.metadata.repositories();
    repositories
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), true, unix_now())
        .await
        .unwrap();
    repositories
        .set_github_review_request_comment(TEST_REPO_ID, &test_owner_id(), REVIEW_COMMENT)
        .await
        .unwrap();
    request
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
    let closed = api_request(
        router(request.state.clone()),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{}", request.request_id),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK);
}

async fn reopen_request(request: &OwnerRequest) {
    let reopened = api_request(
        router(request.state.clone()),
        "POST",
        &format!(
            "/v1/repos/{TEST_REPO_ID}/requests/{}/reopen",
            request.request_id
        ),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(reopened.status(), StatusCode::OK);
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
