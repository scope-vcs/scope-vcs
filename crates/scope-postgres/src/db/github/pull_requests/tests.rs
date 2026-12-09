use super::*;
use crate::db::{MetadataStore, requests::tests::postgres_store};
use scope_domain::{
    github::connection::ConnectGitHubRepository,
    requests::{
        GitHubBranch, GitHubPullRequestJobState, RequestActorRole, RequestBase, StartRequestInput,
    },
    views::ViewId,
};

pub(crate) const REPO: &str = "owner/repo";
pub(crate) const OWNER: &str = "user_owner";

pub(crate) fn oid(digit: char) -> String {
    digit.to_string().repeat(40)
}

pub(crate) async fn submitted_full_view_request(store: &MetadataStore, id: &str) -> Request {
    let mut request = draft_full_view_request(store, id).await;
    request = scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
        lifecycle: scope_domain::requests::RequestLifecycle {
            submitted_at_unix: Some(3),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 3,
        ..request.stored()
    })
    .unwrap();
    crate::db::request_rows::save_request_row(store.db.as_ref(), &request)
        .await
        .unwrap();
    request
}

async fn draft_full_view_request(store: &MetadataStore, id: &str) -> Request {
    store
        .requests()
        .start_request(StartRequestInput {
            id: id.to_string(),
            repo_id: REPO.to_string(),
            name: format!("branch-{}", id.replace('_', "-")),
            author_user_id: OWNER.to_string(),
            title: Some("Carry me".to_string()),
            author_role: RequestActorRole::Owner,
            author_view: ViewId::parse("private").unwrap(),
            view: ViewId::parse("private").unwrap(),
            base: RequestBase::Main {
                review_base_oid: "base".to_string(),
            },
            main_ancestor_oid: "base".to_string(),
            event_id: format!("event_started_{id}"),
            now_unix: 2,
        })
        .await
        .unwrap()
        .request
}

pub(crate) async fn connect(store: &MetadataStore, open_pull_requests: bool) {
    connect_to(store, 42, open_pull_requests).await;
}

pub(crate) async fn connect_to(
    store: &MetadataStore,
    github_repository_id: u64,
    open_pull_requests: bool,
) {
    let repositories = store.repositories();
    repositories
        .connect_github_repository(
            ConnectGitHubRepository {
                repository_id: REPO.to_string(),
                installation_id: 7,
                github_repository_id,
                github_full_name: format!("octo/checks-{github_repository_id}"),
                github_private: true,
                acknowledge_public: false,
                run_import_count: 0,
                user_id: OWNER.to_string(),
                now_unix: 1,
            },
            async || Ok::<_, PostgresError>(true),
        )
        .await
        .unwrap();
    repositories
        .set_github_review_bot_pull_requests(REPO, OWNER, open_pull_requests, 1)
        .await
        .unwrap();
}

pub(crate) async fn push_succeeds(store: &MetadataStore, request_id: &str, head: char, at: u64) {
    queue_branch_push(
        store,
        &GitHubBranch::Request(request_id.to_string()),
        head,
        at,
    )
    .await;
    let requests = store.requests();
    let push = requests
        .claim_due_github_pushes("push_claim", at, at + 100, 1)
        .await
        .unwrap()
        .remove(0);
    requests
        .finish_github_push(
            &push.id,
            "push_claim",
            scope_domain::requests::GitHubPushResult::Succeeded,
            at,
        )
        .await
        .unwrap()
        .unwrap();
}

async fn queue_branch_push(store: &MetadataStore, branch: &GitHubBranch, head: char, at: u64) {
    let connection = store
        .repositories()
        .github_connection(REPO)
        .await
        .unwrap()
        .unwrap();
    crate::db::github::pushes::queue_github_push_for_tests(
        store.db.as_ref(),
        REPO,
        branch,
        Some(&oid(head)),
        &GitHubPushDestination::of(&connection),
        at,
    )
    .await
    .unwrap();
}

async fn carrier(store: &MetadataStore, request_id: &str) -> Option<GitHubPullRequest> {
    github_pull_request(store.db.as_ref(), request_id)
        .await
        .unwrap()
}

pub(crate) async fn claim(store: &MetadataStore, token: &str, at: u64) -> Vec<GitHubPullRequest> {
    store
        .requests()
        .claim_due_github_pull_requests(token, at, at + 100, 10)
        .await
        .unwrap()
}

fn head_of(carrier: &GitHubPullRequest) -> &str {
    match &carrier.intent {
        GitHubPullRequestIntent::Open { head_oid, .. } => head_oid,
        GitHubPullRequestIntent::Close => panic!("expected an open intent"),
    }
}

#[tokio::test]
async fn a_pushed_head_queues_one_carrier_and_the_newest_intent_wins_over_a_running_claim() {
    let store = postgres_store();
    connect(&store, true).await;
    submitted_full_view_request(&store, "req_1").await;
    push_succeeds(&store, "req_1", 'a', 10).await;

    let mut running = claim(&store, "claim_1", 10).await.remove(0);
    assert_eq!(head_of(&running), oid('a'));
    assert_eq!(running.job_state, GitHubPullRequestJobState::Running);
    assert_eq!(running.attempts, 1);

    push_succeeds(&store, "req_1", 'b', 11).await;
    assert!(claim(&store, "claim_2", 11).await.is_empty());

    running.record_opened(
        5,
        "https://github.com/octo/checks/pull/5".into(),
        "main".into(),
        None,
    );
    assert_eq!(
        store
            .requests()
            .finish_github_pull_request(&running, "claim_1", GitHubJobOutcome::Succeeded(()), 12)
            .await
            .unwrap(),
        GitHubPullRequestFinish::Recorded
    );
    assert_eq!(
        store
            .requests()
            .finish_github_pull_request(&running, "claim_1", GitHubJobOutcome::Succeeded(()), 12)
            .await
            .unwrap(),
        GitHubPullRequestFinish::ClaimLost
    );

    let next = claim(&store, "claim_3", 12).await.remove(0);
    assert_eq!(head_of(&next), oid('b'));
    assert_eq!(next.attempts, 1);
    assert_eq!(next.pull_request.as_ref().unwrap().number, 5);

    let expired = claim(&store, "claim_4", 12 + 100).await.remove(0);
    assert_eq!(expired.attempts, 2);
}

#[tokio::test]
async fn a_claim_for_the_old_repository_cannot_record_its_pull_request_after_a_reconnect() {
    let store = postgres_store();
    connect(&store, true).await;
    submitted_full_view_request(&store, "req_1").await;
    push_succeeds(&store, "req_1", 'a', 10).await;
    let mut running = claim(&store, "claim_1", 10).await.remove(0);
    assert_eq!(running.destination.github_repository_id, 42);

    store
        .repositories()
        .disconnect_github_repository(REPO, OWNER)
        .await
        .unwrap();
    connect_to(&store, 43, true).await;
    push_succeeds(&store, "req_1", 'b', 11).await;

    running.record_opened(
        5,
        "https://github.com/octo/checks-42/pull/5".into(),
        "main".into(),
        None,
    );
    assert_eq!(
        store
            .requests()
            .finish_github_pull_request(&running, "claim_1", GitHubJobOutcome::Succeeded(()), 12)
            .await
            .unwrap(),
        GitHubPullRequestFinish::ClaimLost
    );
    let reconnected = claim(&store, "claim_2", 12).await.remove(0);
    assert_eq!(reconnected.destination.github_repository_id, 43);
    assert_eq!(reconnected.pull_request, None);
    assert_eq!(head_of(&reconnected), oid('b'));
}

async fn opened_carrier(store: &MetadataStore) {
    connect(store, true).await;
    submitted_full_view_request(store, "req_1").await;
    push_succeeds(store, "req_1", 'a', 10).await;
    let mut opened = claim(store, "claim_1", 10).await.remove(0);
    opened.record_opened(
        5,
        "https://github.com/octo/checks-42/pull/5".into(),
        "main".into(),
        None,
    );
    opened.record_commented(oid('a'), 11);
    store
        .requests()
        .finish_github_pull_request(&opened, "claim_1", GitHubJobOutcome::Succeeded(()), 11)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_push_to_the_branch_fences_a_carrier_job_already_reading_github() {
    let store = postgres_store();
    opened_carrier(&store).await;
    let requests = store.requests();
    assert!(
        requests
            .requeue_github_pull_request(42, "req_1", 20)
            .await
            .unwrap()
    );
    let reading = claim(&store, "claim_2", 20).await.remove(0);
    assert!(!requests.github_branch_push_pending("req_1").await.unwrap());

    queue_branch_push(&store, &GitHubBranch::Request("req_1".into()), 'b', 21).await;
    assert!(requests.github_branch_push_pending("req_1").await.unwrap());
    assert!(
        !requests
            .github_pull_request_claim_holds("req_1", "claim_2", reading.intent_sequence)
            .await
            .unwrap()
    );
    requests
        .finish_github_pull_request(&reading, "claim_2", GitHubJobOutcome::Succeeded(()), 22)
        .await
        .unwrap();
    assert_eq!(
        carrier(&store, "req_1").await.unwrap().job_state,
        GitHubPullRequestJobState::Queued
    );
}
