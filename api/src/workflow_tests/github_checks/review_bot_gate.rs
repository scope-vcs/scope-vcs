use super::super::fake_github::{PULL_RATE_LIMIT_RESET, rate_limited};
use super::*;
use crate::after_commit::Wakeup;
use crate::use_cases::{
    github::pull_requests::run_due_github_pull_requests,
    github::review_bot_statuses::reconcile_due_review_bot_statuses,
};
use axum::response::IntoResponse;
use futures_util::FutureExt;
use scope_domain::github::review_bots::GitHubReviewBotInput;
use serde_json::json;

const CODEX: &str = "chatgpt-codex-connector[bot]";
const GREPTILE: &str = "greptile-apps[bot]";
const AFTER_PUSH: &str = "2099-01-01T00:00:00Z";
const BEFORE_PUSH: &str = "2001-01-01T00:00:00Z";

async fn gated_request() -> OwnerRequest {
    let request = owner_request(&[]).await;
    let repositories = request.state.metadata.repositories();
    repositories
        .set_github_review_bot_pull_requests(TEST_REPO_ID, &test_owner_id(), true, unix_now())
        .await
        .unwrap();
    repositories
        .set_github_review_bots(
            TEST_REPO_ID,
            &test_owner_id(),
            vec![
                GitHubReviewBotInput {
                    login: CODEX.into(),
                    required: true,
                },
                GitHubReviewBotInput {
                    login: GREPTILE.into(),
                    required: false,
                },
            ],
        )
        .await
        .unwrap();
    push_pass(&request.state, unix_now()).await;
    assert_eq!(
        run_due_github_pull_requests(&request.state, unix_now())
            .await
            .unwrap(),
        1
    );
    request
}

async fn reconcile(request: &OwnerRequest, at_unix: u64) -> usize {
    reconcile_due_review_bot_statuses(&request.state, at_unix)
        .await
        .unwrap()
}

fn codex_state(head: &str, code: &str, security: &str, findings: &str) -> String {
    codex_state_on((head, code, findings), (head, security, findings))
}

fn codex_state_on(code: (&str, &str, &str), security: (&str, &str, &str)) -> String {
    let part = |(commit, status, findings): (&str, &str, &str)| {
        format!(
            "{{\"commit_sha\":\"{commit}\",\"has_any_findings\":{findings},\"has_unresolved_findings\":{findings},\"status\":\"{status}\"}}"
        )
    };
    format!(
        "<!-- codex-pull-request-review-summary -->\n<!-- codex-review-state:v1 {{\"code_review\":{},\"security_review\":{}}} -->\n## Codex Review Summary",
        part(code),
        part(security)
    )
}

async fn codex_comments(request: &OwnerRequest, action: &str, body: &str) {
    request.fake.pulls.comment_as(1, CODEX, body);
    let delivered = webhook(
        &request.state,
        "issue_comment",
        serde_json::json!({
            "action": action,
            "repository": { "id": GITHUB_REPOSITORY_ID },
            "issue": { "number": 1, "pull_request": { "url": "https://api.github.com/x" } },
            "comment": { "body": body, "user": { "login": CODEX } },
        }),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(delivered.status(), StatusCode::NO_CONTENT);
}

async fn bot_states(request: &OwnerRequest) -> (Vec<(String, bool, String)>, String) {
    let checks = request.checks().await;
    let bots = checks["review_bots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bot| {
            (
                bot["login"].as_str().unwrap().to_string(),
                bot["required"].as_bool().unwrap(),
                bot["state"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let status = checks["mergeability"]["status"]
        .as_str()
        .unwrap()
        .to_string();
    (bots, status)
}

fn states(codex: &str, greptile: &str) -> Vec<(String, bool, String)> {
    vec![
        (CODEX.into(), true, codex.into()),
        (GREPTILE.into(), false, greptile.into()),
    ]
}

async fn discussion_ids(request: &OwnerRequest) -> Vec<String> {
    timeline_discussions(request)
        .await
        .iter()
        .map(|discussion| discussion["id"].as_str().unwrap().to_string())
        .collect()
}

async fn timeline_discussions(request: &OwnerRequest) -> Vec<serde_json::Value> {
    let uri = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/{}/timeline",
        request.request_id
    );
    let page = request.state.get(uri, &bearer_header()).ok().await;
    page["discussions"].as_array().unwrap().clone()
}

async fn listed_status(request: &OwnerRequest) -> serde_json::Value {
    let uri = format!("/v1/repos/{TEST_REPO_ID}/requests");
    let listed = request.state.get(uri, &bearer_header()).ok().await;
    listed["requests"][0]["mergeability"]["status"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_required_bot_holds_the_merge_until_it_finishes_the_latest_head() {
    let request = gated_request().await;
    let (fake, head) = (&request.fake, request.tested().await);
    let now = unix_now();
    assert_eq!(
        bot_states(&request).await,
        (
            states("not_started", "not_started"),
            "ReviewsPending".into()
        )
    );
    assert_eq!(listed_status(&request).await, "ReviewsPending");

    fake.pulls.react_as(1, CODEX, "eyes", AFTER_PUSH);
    fake.pulls.react_as(1, GREPTILE, "+1", BEFORE_PUSH);
    codex_comments(
        &request,
        "created",
        &codex_state(&head, "completed", "running", "null"),
    )
    .await;
    assert_eq!(reconcile(&request, now).await, 1);
    assert_eq!(
        bot_states(&request).await,
        (states("working", "not_started"), "ReviewsPending".into())
    );

    fake.pulls.react_as(1, CODEX, "+1", AFTER_PUSH);
    assert_eq!(reconcile(&request, now + 1).await, 0);
    codex_comments(
        &request,
        "edited",
        &codex_state(&head, "completed", "completed", "false"),
    )
    .await;
    assert_eq!(reconcile(&request, now + 1).await, 1);
    assert_eq!(
        bot_states(&request).await,
        (states("clear", "not_started"), "Ready".into())
    );
    assert_eq!(listed_status(&request).await, "Ready");

    fake.pulls.review_as(1, 201, GREPTILE, &head);
    fake.pulls.rate_limited_once.store(true, Ordering::SeqCst);
    assert_eq!(reconcile(&request, now + 1_000).await, 1);
    assert_eq!(reconcile(&request, now + 2_000).await, 0);
    assert_eq!(
        bot_states(&request).await,
        (states("clear", "not_started"), "Ready".into())
    );
    request
        .state
        .metadata
        .requests()
        .requeue_github_review_bot_reconcile(GITHUB_REPOSITORY_ID, 1, now + 2_000)
        .await
        .unwrap();
    assert_eq!(reconcile(&request, now + 2_000).await, 1);
    assert_eq!(
        bot_states(&request).await,
        (states("clear", "working"), "Ready".into())
    );

    request.revise("revised work\n").await;
    push_pass(&request.state, unix_now()).await;
    codex_comments(
        &request,
        "edited",
        &codex_state_on(
            (&request.tested().await, "completed", "false"),
            (&head, "completed", "false"),
        ),
    )
    .await;
    reconcile_now(&request).await;
    assert_eq!(
        bot_states(&request).await,
        (states("clear", "not_started"), "Ready".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_required_bot_lets_a_waiting_auto_merge_through_at_once() {
    let request = gated_request().await;
    request.enable_auto_merge().await;
    let now = unix_now();
    assert_eq!(auto_merge_pass(&request.state, now).await, 1);
    assert_eq!(auto_merge_pass(&request.state, now).await, 0);

    let head = request.tested().await;
    let finished = codex_state(&head, "completed", "completed", "false");
    codex_comments(&request, "created", &finished).await;
    assert_eq!(reconcile(&request, unix_now()).await, 1);
    assert_eq!(auto_merge_pass(&request.state, now).await, 1);
    assert_eq!(request.auto_merge().await["intent"]["status"], "Fulfilled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unresolved_bot_discussion_blocks_the_merge_until_it_is_resolved() {
    let request = gated_request().await;
    let head = request.tested().await;
    codex_comments(
        &request,
        "created",
        &codex_state(&head, "completed", "completed", "false"),
    )
    .await;
    reconcile(&request, unix_now()).await;
    assert_eq!(
        bot_states(&request).await,
        (states("clear", "not_started"), "Ready".into())
    );

    super::review_imports::import_bot_findings(&request, GREPTILE, &head, &[201]).await;
    list_threads(&request.fake, &head, true);
    reconcile_now(&request).await;
    assert_eq!(
        bot_states(&request).await.1,
        "ReviewFindingsOpen".to_string()
    );

    let wake = request.state.wakeups.get(Wakeup::GitHubReviewBotStatuses);
    let _ = wake.notified().now_or_never();
    let discussion_id = discussion_ids(&request).await.remove(0);
    let uri = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/{}/threads/{}/resolve",
        request.request_id, discussion_id
    );
    request
        .state
        .post(uri, &bearer_header(), None)
        .expect_status(StatusCode::OK)
        .await;
    assert!(wake.notified().now_or_never().is_none());
    reconcile_now(&request).await;
    assert!(request.fake.resolution_attempts.lock().unwrap().is_empty());
    assert_eq!(bot_states(&request).await.1, "Ready".to_string());
}

async fn reconcile_now(request: &OwnerRequest) {
    let at_unix = unix_now();
    request
        .state
        .metadata
        .requests()
        .requeue_github_review_bot_reconcile(GITHUB_REPOSITORY_ID, 1, at_unix)
        .await
        .unwrap();
    assert_eq!(reconcile(request, at_unix).await, 1);
}

fn list_threads(fake: &FakeGitHub, oid: &str, can_resolve: bool) {
    *fake.review_threads.lock().unwrap() = json!({
        "state": "OPEN", "headRefOid": oid,
        "reviewThreads": {
            "pageInfo": { "hasNextPage": false },
            "nodes": [
                { "id": "other", "isResolved": false, "viewerCanResolve": true,
                  "comments": { "nodes": [{ "fullDatabaseId": "202" }] } },
                { "id": "target", "isResolved": false, "viewerCanResolve": can_resolve,
                  "comments": { "nodes": [{ "fullDatabaseId": "201" }] } }
            ]
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_resolution_retries_only_the_matching_codex_thread_and_waits_for_the_summary() {
    let request = gated_request().await;
    let old = request.tested().await;
    let fake = &request.fake;
    super::review_imports::import_bot_findings(&request, CODEX, &old, &[201]).await;
    let id = discussion_ids(&request).await.remove(0);
    request.revise("fixed\n").await;
    push_pass(&request.state, unix_now()).await;
    let head = request.tested().await;
    let uri = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/{}/threads/{id}",
        request.request_id
    );
    request
        .state
        .post(format!("{uri}/resolve"), &bearer_header(), None)
        .ok()
        .await;
    codex_comments(
        &request,
        "edited",
        &codex_state_on((&head, "completed", "false"), (&head, "completed", "true")),
    )
    .await;

    list_threads(fake, &old, true);
    reconcile_now(&request).await;
    list_threads(fake, &head, false);
    reconcile_now(&request).await;
    request
        .state
        .post(format!("{uri}/reopen"), &bearer_header(), None)
        .ok()
        .await;
    list_threads(fake, &head, true);
    reconcile_now(&request).await;
    assert!(fake.resolution_attempts.lock().unwrap().is_empty());
    assert_eq!(bot_states(&request).await.1, "ReviewFindingsOpen");
    request
        .state
        .post(format!("{uri}/resolve"), &bearer_header(), None)
        .ok()
        .await;
    *fake.resolution_error.lock().unwrap() =
        Some(axum::Json(json!({ "errors": [{ "message": "resolution failed" }] })).into_response());
    assert_eq!(reconcile(&request, unix_now()).await, 1);
    assert_eq!(*fake.resolution_attempts.lock().unwrap(), ["target"]);
    assert_eq!(bot_states(&request).await.1, "ReviewsPending");
    assert_eq!(reconcile(&request, unix_now() + 1000).await, 1);
    assert_eq!(
        *fake.resolution_attempts.lock().unwrap(),
        ["target", "target"]
    );
    assert_eq!(bot_states(&request).await.1, "ReviewsPending");

    codex_comments(
        &request,
        "edited",
        &codex_state(&head, "completed", "completed", "false"),
    )
    .await;
    reconcile_now(&request).await;
    assert_eq!(bot_states(&request).await.1, "Ready");
    assert_eq!(fake.resolution_attempts.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_github_response_cannot_acknowledge_a_new_resolution() {
    let request = gated_request().await;
    let head = request.tested().await;
    super::review_imports::import_bot_findings(&request, CODEX, &head, &[201, 202]).await;
    let discussions = timeline_discussions(&request).await;
    let transition = async |id: &str, action: &str| {
        let uri = format!(
            "/v1/repos/{TEST_REPO_ID}/requests/{}/threads/{id}/{action}",
            request.request_id
        );
        request.state.post(uri, &bearer_header(), None).ok().await;
    };
    for discussion in &discussions {
        transition(discussion["id"].as_str().unwrap(), "resolve").await;
    }
    let store = request.state.metadata.requests();
    let now = unix_now();
    let job = store
        .claim_due_github_review_bot_reconciles(now, now + 300, 1)
        .await
        .unwrap()
        .remove(0);
    let pending = store
        .github_thread_sync(&request.request_id)
        .await
        .unwrap()
        .pending;
    assert_eq!(pending.len(), 2);
    let (client, link) = &pending[0];
    let id = discussions
        .iter()
        .find(|d| d["client_discussion_id"] == *client)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let failed = store
        .sync_github_resolution(&job, client, link, &head, async || {
            Err(crate::error::ApiError::conflict("GitHub timed out"))
        })
        .await;
    assert!(failed.is_err());
    let retry = store.github_thread_sync(&request.request_id).await.unwrap();
    assert_eq!(retry.pending, [pending[1].clone(), pending[0].clone()]);
    let mut resolved = false;
    let sync = store.sync_github_resolution(&job, client, link, &head, async || {
        resolved = true;
        transition(id, "reopen").await;
        transition(id, "resolve").await;
        Ok::<_, scope_postgres::error::PostgresError>(())
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), sync)
        .await
        .unwrap()
        .unwrap();
    assert!(resolved);
    assert_eq!(
        store
            .github_thread_sync(&request.request_id)
            .await
            .unwrap()
            .pending,
        pending
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn throttled_thread_sync_defers_status_reads_and_prioritizes_untouched_threads() {
    let request = gated_request().await;
    let head = request.tested().await;
    let fake = &request.fake;
    super::review_imports::import_bot_findings(&request, CODEX, &head, &[201, 202]).await;
    list_threads(fake, &head, true);
    for id in discussion_ids(&request).await {
        let uri = format!(
            "/v1/repos/{TEST_REPO_ID}/requests/{}/threads/{id}/resolve",
            request.request_id
        );
        request.state.post(uri, &bearer_header(), None).ok().await;
    }
    fake.pulls.react_as(1, GREPTILE, "eyes", AFTER_PUSH);
    fake.pulls.rate_limited_once.store(true, Ordering::SeqCst);
    let listing_reset = PULL_RATE_LIMIT_RESET;
    assert_eq!(reconcile(&request, unix_now()).await, 1);
    assert!(fake.resolution_attempts.lock().unwrap().is_empty());
    assert_eq!(bot_states(&request).await.0[1].2, "not_started");
    assert_eq!(reconcile(&request, listing_reset - 1).await, 0);

    let mutation_reset = listing_reset + 1000;
    *fake.resolution_error.lock().unwrap() =
        Some(rate_limited(StatusCode::TOO_MANY_REQUESTS, mutation_reset));
    fake.client_clock_unix
        .store(listing_reset, Ordering::SeqCst);
    assert_eq!(reconcile(&request, listing_reset).await, 1);
    assert_eq!(*fake.resolution_attempts.lock().unwrap(), ["target"]);
    assert_eq!(bot_states(&request).await.0[1].2, "not_started");
    reconcile_now(&request).await;
    assert_eq!(*fake.resolution_attempts.lock().unwrap(), ["target"]);
    assert_eq!(reconcile(&request, mutation_reset - 1).await, 0);
    fake.client_clock_unix
        .store(mutation_reset, Ordering::SeqCst);
    assert_eq!(reconcile(&request, mutation_reset).await, 1);
    assert_eq!(
        *fake.resolution_attempts.lock().unwrap(),
        ["target", "other", "target"]
    );
    assert_eq!(bot_states(&request).await.0[1].2, "working");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_resolutions_wake_the_worker_and_require_current_access_and_link() {
    let request = gated_request().await;
    let state = &request.state;
    let head = request.tested().await;
    insert_reader(state).await;
    super::review_imports::import_bot_findings(&request, CODEX, &head, &[201]).await;
    list_threads(&request.fake, &head, true);
    let id = discussion_ids(&request).await.remove(0);
    let uri = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/{}/threads/{id}",
        request.request_id
    );
    let wake = state.wakeups.get(Wakeup::GitHubReviewBotStatuses);
    let _ = wake.notified().now_or_never();
    state
        .post(format!("{uri}/resolve"), &reader(), None)
        .ok()
        .await;
    assert!(wake.notified().now_or_never().is_some());

    state
        .metadata
        .repositories()
        .remove_repository_member(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &test_owner_id(),
            &scope_postgres::db::scope_user_id_for_auth_identity("clerk", READER_SUBJECT),
            unix_now(),
        )
        .await
        .unwrap();
    assert_eq!(reconcile(&request, unix_now()).await, 1);
    assert!(request.fake.resolution_attempts.lock().unwrap().is_empty());

    state
        .post(
            format!("{uri}/reopen-and-reply"),
            &bearer_header(),
            r#"{"body_markdown":"Still open","client_reply_id":"follow-up","wait_after_reply":false}"#,
        )
        .ok()
        .await;
    state
        .metadata
        .admin()
        .execute_for_tests(
            "DO $$ BEGIN ASSERT NOT EXISTS (
                SELECT 1 FROM scope_request_discussions
                WHERE status = 'Open' AND (pending_github_resolution_link_id IS NOT NULL
                    OR github_resolution_attempted_at IS NOT NULL)
            ); END $$",
        )
        .await
        .unwrap();
    state
        .post(format!("{uri}/resolve"), &reader(), None)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    assert!(wake.notified().now_or_never().is_none());
    state
        .post(format!("{uri}/resolve"), &bearer_header(), None)
        .ok()
        .await;
    state
        .metadata
        .admin()
        .execute_for_tests("UPDATE scope_github_connections SET link_id = gen_random_uuid()::text")
        .await
        .unwrap();
    assert_eq!(reconcile(&request, unix_now()).await, 1);
    assert!(request.fake.resolution_attempts.lock().unwrap().is_empty());
}
