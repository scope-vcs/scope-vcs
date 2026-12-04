use super::*;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use scope_domain::requests::{
    GitHubPullRequest, GitHubPullRequestJobState, review_request_comment_body,
};

mod stacked;

const REVIEW_COMMENT: &str = "@bot review";
const FAR_FUTURE_UNIX: u64 = 4_102_444_800;

async fn opted_in_request(label: &str) -> OwnerRequest {
    let request = owner_request(label, &[REQUIRED_CHECK]).await;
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

async fn pull_request_pass(state: &AppState) -> usize {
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

async fn retitle(request: &OwnerRequest, title: &str, description: &str) {
    let edited = api_request(
        router(request.state.clone()),
        "PATCH",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{}", request.request_id),
        Some(&bearer_header()),
        Some(
            &serde_json::json!({ "title": title, "description_markdown": description }).to_string(),
        ),
    )
    .await;
    assert_eq!(edited.status(), StatusCode::OK);
}

async fn revise(request: &OwnerRequest, contents: &str) {
    push_change(
        &request.source,
        &request.remote,
        "refs/heads/checks",
        "request.txt",
        contents,
        "revise request",
    )
    .unwrap();
    push_pass(&request.state, unix_now()).await;
}

async fn carried_on_published_main(label: &str) -> OwnerRequest {
    let request = owner_request(label, &[]).await;
    let state = &request.state;
    state
        .metadata
        .repositories()
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), true, unix_now())
        .await
        .unwrap();
    expect_json(
        crate::workflow_tests::git_request_refs::github_main_publication::set_publication(
            state, true,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    while push_pass(state, unix_now()).await > 0 {}
    assert_eq!(pull_request_pass(state).await, 1);
    request
}

async fn revise_and_merge(request: &OwnerRequest) {
    revise(request, "revised work\n").await;
    assert_eq!(
        request.fake.branch_head(&request.branch()),
        Some(request.head())
    );
    let merged = api_request(
        router(request.state.clone()),
        "POST",
        &repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &request.request_id),
        Some(&bearer_header()),
        None,
    )
    .await;
    expect_json(merged, StatusCode::OK).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carrier_job_that_read_github_before_a_revision_and_merge_keeps_the_branch() {
    let request = carried_on_published_main("carrier-read-before-revision").await;
    let (state, fake) = (&request.state, &request.fake);
    let requests = state.metadata.requests();
    let now = unix_now();
    assert!(
        requests
            .requeue_github_pull_request(GITHUB_REPOSITORY_ID, &request.request_id, now)
            .await
            .unwrap()
    );
    let reading = requests
        .claim_due_github_pull_requests("read_before_revision", now, now + 300, 1)
        .await
        .unwrap()
        .remove(0);

    revise_and_merge(&request).await;
    requests
        .finish_github_pull_request(
            &reading,
            "read_before_revision",
            scope_postgres::db::GitHubJobOutcome::Succeeded(()),
            None,
            unix_now(),
        )
        .await
        .unwrap();
    while push_pass(state, unix_now()).await > 0 {}
    assert_eq!(fake.branch_head(&request.branch()), Some(request.head()));
    assert_eq!(fake.pulls.pull(1)["state"], "open");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revision_merged_before_the_carrier_reads_github_again_keeps_its_branch() {
    let request = carried_on_published_main("carrier-revised-then-merged").await;
    let (state, fake) = (&request.state, &request.fake);
    revise_and_merge(&request).await;
    while push_pass(state, unix_now()).await > 0 {}
    assert_eq!(fake.branch_head(&request.branch()), Some(request.head()));
    assert_eq!(fake.pulls.pull(1)["state"], "open");

    let main_oid = fake.branch_head("main").unwrap();
    fake.pulls
        .merge_as(1, "octocat", &request.head(), &main_oid);
    while run_due_github_pull_requests(state, FAR_FUTURE_UNIX)
        .await
        .unwrap()
        > 0
    {}
    while push_pass(state, FAR_FUTURE_UNIX).await > 0 {}
    assert_eq!(fake.branch_head(&request.branch()), None);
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
    let request = opted_in_request("carrier-create").await;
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
    assert_eq!(comments(fake), vec![(1, review_request(&request.head()))]);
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
        Some(&(2, review_request(&request.head())))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_pull_request_from_the_branch_is_adopted_instead_of_duplicated() {
    let request = opted_in_request("carrier-adopt").await;
    let (state, fake) = (&request.state, &request.fake);
    let existing = fake.pulls.open(&request.branch(), "main");

    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
    assert_eq!(
        comments(fake),
        vec![(existing, review_request(&request.head()))]
    );
    assert_eq!(
        request.checks().await["github_pull_request"]["number"],
        existing
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_pull_request_permission_gives_up_with_a_clear_error() {
    let request = opted_in_request("carrier-permission").await;
    let (state, fake) = (&request.state, &request.fake);
    fake.pulls.forbidden.store(true, Ordering::SeqCst);

    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 1);
    let failed = request.checks().await["github_pull_request"].clone();
    assert_eq!(failed["state"], "failed");
    assert_eq!(
        failed["error"],
        crate::github::pull_requests::PULL_REQUEST_PERMISSION_MESSAGE
    );
    assert_eq!(pull_request_pass(state).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_on_github_wins_over_a_stale_opened_delivery_and_is_not_undone() {
    let request = opted_in_request("carrier-closed-on-github").await;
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
async fn turning_the_setting_off_stops_a_queued_pull_request() {
    let request = opted_in_request("carrier-turned-off").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    state
        .metadata
        .repositories()
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), false, unix_now())
        .await
        .unwrap();

    assert_eq!(pull_request_pass(state).await, 1);
    assert!(fake.pulls.pulls.lock().unwrap().is_empty());
    assert!(comments(fake).is_empty());
    assert_eq!(
        request.checks().await["github_pull_request"],
        serde_json::Value::Null
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limit_waits_for_its_reset_instead_of_failing() {
    let request = opted_in_request("carrier-rate-limited").await;
    let (state, fake) = (&request.state, &request.fake);
    fake.pulls.rate_limited_once.store(true, Ordering::SeqCst);
    push_pass(state, unix_now()).await;

    assert_eq!(pull_request_pass(state).await, 1);
    assert!(fake.pulls.pulls.lock().unwrap().is_empty());
    let waiting = request.checks().await["github_pull_request"].clone();
    assert_eq!(waiting["state"], "opening");
    assert!(
        waiting["error"].as_str().unwrap().contains("rate limit"),
        "{waiting}"
    );
    assert_eq!(pull_request_pass(state).await, 0);
    assert_eq!(
        run_due_github_pull_requests(state, FAR_FUTURE_UNIX)
            .await
            .unwrap(),
        1
    );
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_counts_only_when_github_confirms_it() {
    let request = opted_in_request("carrier-unreachable-close").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;

    close_request(&request).await;
    fake.pulls.writes_unreachable.store(true, Ordering::SeqCst);
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    let retrying = request.checks().await["github_pull_request"].clone();
    assert_eq!(retrying["state"], "open");
    assert_eq!(
        retrying["error"],
        "The Scope GitHub App cannot reach this pull request on GitHub."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_request_already_on_github_for_the_head_is_not_posted_again() {
    let request = opted_in_request("carrier-comment-once").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;
    assert_eq!(comments(fake).len(), 1);

    revise(&request, "revised work\n").await;
    fake.pulls
        .comment_as_app(1, &review_request(&request.head()));
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(comments(fake).len(), 2);
    assert_eq!(pull_request_pass(state).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_request_gets_no_pull_request_when_github_turned_public_before_the_webhook() {
    let request = opted_in_request("carrier-unannounced-public").await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editing_the_request_rewrites_the_title_and_body_scope_wrote() {
    let request = opted_in_request("carrier-retitled").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;

    retitle(&request, "Parser fix, take two", "Now with tests.").await;
    assert_eq!(pull_request_pass(state).await, 1);
    let pull = fake.pulls.pull(1);
    assert_eq!(pull["title"], "Parser fix, take two");
    let body = pull["body"].as_str().unwrap();
    assert!(
        body.starts_with("Review copy of [this Scope request]("),
        "{body}"
    );
    assert!(body.ends_with("\n\nNow with tests."), "{body}");
    assert_eq!(pull_request_pass(state).await, 0);
    assert_eq!(comments(fake).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_pull_request_keeps_the_title_and_body_its_author_wrote() {
    let request = opted_in_request("carrier-adopted-text").await;
    let (state, fake) = (&request.state, &request.fake);
    let adopted = fake.pulls.open(&request.branch(), "main");
    fake.pulls.pulls.lock().unwrap()[0]["title"] = "Written by hand".into();
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;

    retitle(&request, "Scope title", "Scope description").await;
    pull_request_pass(state).await;
    assert_eq!(fake.pulls.pull(adopted)["title"], "Written by hand");
    assert_eq!(fake.pulls.pull(adopted)["body"], "");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_delivered_before_the_first_run_saved_the_pull_request_still_wins() {
    let request = opted_in_request("carrier-early-close").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let requests = state.metadata.requests();
    let now = unix_now();
    let mut opening = requests
        .claim_due_github_pull_requests("first_run", now, now + 300, 1)
        .await
        .unwrap()
        .remove(0);
    let number = fake.pulls.open(&request.branch(), "main");
    opening.record_opened(
        number,
        format!("https://github.com/{GITHUB_FULL_NAME}/pull/{number}"),
        "main".into(),
        None,
    );

    fake.pulls.close_as(number, "octocat");
    let delivered = webhook(
        state,
        "pull_request",
        pull_request_delivery(&request, "closed", "closed"),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(delivered.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        requests
            .finish_github_pull_request(
                &opening,
                "first_run",
                scope_postgres::db::GitHubJobOutcome::Succeeded(()),
                None,
                now
            )
            .await
            .unwrap(),
        scope_postgres::db::GitHubPullRequestFinish::Recorded
    );

    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "closed_on_github"
    );
    revise(&request, "revised work\n").await;
    pull_request_pass(state).await;
    assert!(comments(fake).is_empty());
    assert_eq!(fake.pulls.pulls.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_a_request_closes_a_carrier_whose_number_was_never_recorded() {
    let request = opted_in_request("carrier-unrecorded-close").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let lost = fake.pulls.open(&request.branch(), "main");

    close_request(&request).await;
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(lost)["state"], "closed");
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "closed"
    );
    assert_eq!(pull_request_pass(state).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_the_setting_off_fences_a_run_already_in_flight() {
    let request = opted_in_request("carrier-fenced").await;
    let (state, fake) = (&request.state, &request.fake);
    push_pass(state, unix_now()).await;
    let disabling = state.clone();
    *fake.pulls.before_lookup.lock().unwrap() = Some(Box::new(move || {
        Box::pin(async move {
            disabling
                .metadata
                .repositories()
                .set_github_review_bot_pull_requests(
                    TEST_REPO_ID,
                    &test_owner_id(),
                    false,
                    unix_now(),
                )
                .await
                .unwrap();
        })
    }));

    assert_eq!(
        run_due_github_pull_requests(state, FAR_FUTURE_UNIX)
            .await
            .unwrap(),
        2
    );
    assert!(fake.pulls.pulls.lock().unwrap().is_empty());
    assert!(comments(fake).is_empty());
    assert_eq!(pull_request_pass(state).await, 0);
    assert_eq!(
        request.checks().await["github_pull_request"],
        serde_json::Value::Null
    );
}

fn squash_onto_main(request: &OwnerRequest) -> String {
    let source = &request.source;
    let work = git_stdout_text(source, &["rev-parse", "HEAD^{tree}"], "read request work")
        .unwrap()
        .trim()
        .to_string();
    let main = git_stdout_text(
        source,
        &["rev-list", "--max-parents=0", "HEAD"],
        "read main",
    )
    .unwrap()
    .trim()
    .to_string();
    let squash = git_stdout_text(
        source,
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "commit-tree",
            &work,
            "-p",
            &main,
            "-m",
            "Squashed request",
        ],
        "squash the request",
    )
    .unwrap()
    .trim()
    .to_string();
    run_git(
        Some(source),
        &["checkout", "--detach", &squash],
        "check out the squash",
    )
    .unwrap();
    squash
}

async fn push_main(request: &OwnerRequest) {
    configure_push_intent_header(
        &request.state,
        &request.source,
        &request.remote,
        &test_owner_id(),
    )
    .await;
    run_git(
        Some(&request.source),
        &[
            "push",
            &request.remote,
            &format!("HEAD:refs/heads/{DEFAULT_GIT_BRANCH}"),
        ],
        "mirror GitHub main",
    )
    .unwrap();
}

async fn observe_merge(request: &OwnerRequest, pull_request_head: &str, merge_commit: &str) {
    request
        .fake
        .pulls
        .merge_as(1, "octocat", pull_request_head, merge_commit);
    let delivered = webhook(
        &request.state,
        "pull_request",
        pull_request_delivery(request, "closed", "closed"),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(delivered.status(), StatusCode::NO_CONTENT);
    pull_request_pass(&request.state).await;
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "merged"
    );
}

async fn assert_landed(request: &OwnerRequest, head: &str, main: &str) {
    let landed = stored_request(&request.state, &request.request_id).await;
    assert_eq!(landed.state(), RequestState::Merged);
    assert_eq!(landed.merged_head_oid(), Some(head));
    assert_eq!(landed.merged_main_oid(), Some(main));
    assert_eq!(landed.merged_by_user_id(), Some(test_owner_id().as_str()));
    assert!(request.fake.branch_head(&request.branch()).is_some());
    push_pass(&request.state, unix_now()).await;
    assert_eq!(request.fake.branch_head(&request.branch()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_main_push_lands_a_request_squash_merged_on_github_at_its_head() {
    for merged_at_request_head in [true, false] {
        let request = opted_in_request("carrier-squash-then-main").await;
        let state = &request.state;
        push_pass(state, unix_now()).await;
        pull_request_pass(state).await;
        let pull_request_head = request.head();
        if !merged_at_request_head {
            revise(&request, "work GitHub never merged\n").await;
        }
        let head = request.head();
        let squash = squash_onto_main(&request);

        observe_merge(&request, &pull_request_head, &squash).await;
        assert_eq!(
            stored_request(state, &request.request_id).await.state(),
            RequestState::Open
        );
        push_main(&request).await;

        if merged_at_request_head {
            assert_landed(&request, &head, &squash).await;
        } else {
            assert_eq!(pull_request_pass(state).await, 1);
            assert_eq!(
                stored_request(state, &request.request_id).await.state(),
                RequestState::Open
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_seen_after_main_already_holds_it_lands_the_request_as_the_main_pusher() {
    let request = opted_in_request("carrier-main-then-squash").await;
    let state = &request.state;
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;
    let head = request.head();
    let squash = squash_onto_main(&request);

    push_main(&request).await;
    assert_eq!(
        stored_request(state, &request.request_id).await.state(),
        RequestState::Open
    );
    observe_merge(&request, &head, &squash).await;

    assert_landed(&request, &head, &squash).await;
}

async fn merged_carrier(state: &AppState) -> GitHubPullRequest {
    state
        .metadata
        .requests()
        .merged_github_pull_requests(TEST_REPO_ID)
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_landing_that_fails_keeps_the_merge_and_retries_on_the_jobs_attempts_and_backoff() {
    let request = opted_in_request("carrier-landing-fails").await;
    let state = &request.state;
    push_pass(state, unix_now()).await;
    pull_request_pass(state).await;
    let head = request.head();
    let squash = squash_onto_main(&request);
    push_main(&request).await;
    let admin = state.metadata.admin();
    admin
        .execute_for_tests(
            "CREATE FUNCTION reject_landing() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 IF NEW.merged_at_unix IS NOT NULL THEN
                     RAISE EXCEPTION 'landing failed';
                 END IF;
                 RETURN NEW;
             END $$;
             CREATE TRIGGER reject_landing BEFORE UPDATE ON scope_requests
                 FOR EACH ROW EXECUTE FUNCTION reject_landing()",
        )
        .await
        .unwrap();

    observe_merge(&request, &head, &squash).await;
    let retrying = merged_carrier(state).await;
    assert_eq!(retrying.job_state, GitHubPullRequestJobState::Queued);
    assert_eq!(retrying.attempts, 1);
    assert!(retrying.last_error.is_some());
    assert_eq!(pull_request_pass(state).await, 0);

    assert_eq!(
        run_due_github_pull_requests(state, FAR_FUTURE_UNIX)
            .await
            .unwrap(),
        1
    );
    let retried = merged_carrier(state).await;
    assert_eq!(retried.job_state, GitHubPullRequestJobState::Queued);
    assert_eq!(retried.attempts, 2);
    assert_eq!(
        stored_request(state, &request.request_id).await.state(),
        RequestState::Open
    );

    admin
        .execute_for_tests(
            "UPDATE scope_github_pull_requests SET attempts = 4, next_attempt_at_unix = 0",
        )
        .await
        .unwrap();
    request
        .fake
        .pulls
        .rate_limited_once
        .store(true, Ordering::SeqCst);
    assert_eq!(pull_request_pass(state).await, 1);
    let rate_limited = merged_carrier(state).await;
    assert_eq!(rate_limited.job_state, GitHubPullRequestJobState::Queued);
    assert_eq!(rate_limited.attempts, 5);
    assert!(rate_limited.last_error.unwrap().contains("rate limit"));
    assert_eq!(
        run_due_github_pull_requests(state, FAR_FUTURE_UNIX - 1)
            .await
            .unwrap(),
        0
    );

    admin
        .execute_for_tests("DROP TRIGGER reject_landing ON scope_requests")
        .await
        .unwrap();
    observe_merge(&request, &head, &squash).await;
    assert_landed(&request, &head, &squash).await;
}
