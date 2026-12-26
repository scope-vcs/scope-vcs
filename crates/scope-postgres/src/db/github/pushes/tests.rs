use super::queue_github_push_for_tests as queue_github_push;
use super::*;
use crate::db::{
    github::pull_requests::tests::oid,
    locks::{backend_pid, in_transaction},
    requests::tests::postgres_store,
};
use scope_domain::requests::GitHubPushState;
use sea_orm::DatabaseConnection;
use std::time::{SystemTime, UNIX_EPOCH};

const REPO: &str = "owner/repo";

fn destination() -> GitHubPushDestination {
    GitHubPushDestination {
        installation_id: 7,
        github_repository_id: 42,
        github_full_name: "octo/checks".into(),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn queue_github_branch_deletion(
    db: &DatabaseConnection,
    repo_id: &str,
    request_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    in_transaction(db, async |tx| {
        super::queue_github_branch_deletion(tx, repo_id, request_id, now_unix).await
    })
    .await
}

async fn queue(db: &DatabaseConnection, request_id: &str, target: Option<char>, at: u64) {
    queue_github_push(
        db,
        REPO,
        &GitHubBranch::Request(request_id.to_string()),
        target.map(oid).as_deref(),
        &destination(),
        at,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_branch_is_pushed_by_one_claim_at_a_time_and_the_newest_push_wins() {
    let store = postgres_store();
    let requests = store.requests();
    let db = store.db.as_ref();
    let t = now();
    queue(db, "req_1", Some('a'), t).await;
    queue(db, "req_2", Some('c'), t).await;

    let first = requests
        .claim_due_github_pushes("claim_1", t, t + 100, 10, &[])
        .await
        .unwrap();
    assert_eq!(first.len(), 2);
    let pushed = first
        .iter()
        .find(|push| push.branch == GitHubBranch::Request("req_1".into()))
        .unwrap()
        .clone();
    assert_eq!(pushed.target_oid.as_deref(), Some(oid('a').as_str()));
    assert_eq!(pushed.destination, destination());
    assert_eq!(pushed.state, GitHubPushState::Running);
    assert_eq!(pushed.attempts, 1);

    queue(db, "req_1", Some('b'), t + 1).await;
    assert!(
        requests
            .claim_due_github_pushes("claim_2", t + 1, t + 100, 10, &[])
            .await
            .unwrap()
            .is_empty()
    );
    let finished = requests
        .finish_github_push(
            &pushed.id,
            "claim_1",
            scope_domain::requests::GitHubPushResult::Succeeded,
            t + 2,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(finished.state, GitHubPushState::Succeeded);
    assert!(
        requests
            .finish_github_push(
                &pushed.id,
                "claim_1",
                scope_domain::requests::GitHubPushResult::Succeeded,
                t + 2
            )
            .await
            .unwrap()
            .is_none()
    );

    let next = requests
        .claim_due_github_pushes("claim_3", t + 2, t + 100, 10, &[])
        .await
        .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].target_oid.as_deref(), Some(oid('b').as_str()));
    assert_eq!(
        crate::db::github::pushes::latest_github_push(requests.db.as_ref(), "req_1")
            .await
            .unwrap()
            .unwrap(),
        next[0]
    );
}

#[tokio::test]
async fn two_servers_that_race_for_one_push_never_both_get_it() {
    let store = postgres_store();
    let requests = store.requests();
    let db = store.db.as_ref();
    let t = now();
    queue(db, "req_1", Some('a'), t).await;

    let blocker = db.begin().await.unwrap();
    lock_repository(&blocker, REPO, RepositoryLock::Lifecycle)
        .await
        .unwrap();
    let blocker_pid = backend_pid(&blocker).await;
    let release = async {
        let both_waiting = async {
            let waiting = "SELECT count(*) AS waiting FROM pg_stat_activity
                WHERE $1 = ANY(pg_blocking_pids(pid))";
            loop {
                let row = db.pg_one(waiting, [blocker_pid.into()]).await.unwrap();
                if row.unwrap().col::<i64>("waiting").unwrap() == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(60), both_waiting)
            .await
            .unwrap();
        blocker.commit().await.unwrap();
    };
    let claim = |token| requests.claim_due_github_pushes(token, t, t + 100, 1, &[]);
    let (first, second, ()) = tokio::join!(claim("server_1"), claim("server_2"), release);
    assert_eq!(first.unwrap().len() + second.unwrap().len(), 1);
}

#[tokio::test]
async fn a_busy_repositorys_backlog_does_not_hide_another_repositorys_push() {
    let store = postgres_store();
    let requests = store.requests();
    let db = store.db.as_ref();
    let t = now();
    queue(db, "req_1", Some('a'), t).await;
    queue(db, "req_2", Some('b'), t).await;
    let branch = GitHubBranch::Request("req_3".into());
    let target = oid('c');
    queue_github_push(
        db,
        "owner/other",
        &branch,
        Some(&target),
        &destination(),
        t + 1,
    )
    .await
    .unwrap();

    let claimed = requests
        .claim_due_github_pushes("claim_1", t + 1, t + 100, 1, &[REPO.to_string()])
        .await
        .unwrap();
    let repos = claimed.iter().map(|push| push.repo_id.as_str());
    assert_eq!(repos.collect::<Vec<_>>(), ["owner/other"]);
}

#[tokio::test]
async fn only_a_branch_scope_pushed_is_deleted_from_where_it_was_pushed_and_only_once() {
    let store = postgres_store();
    let requests = store.requests();
    let db = store.db.as_ref();
    let t = now();
    queue_github_branch_deletion(db, REPO, "req_never_pushed", t)
        .await
        .unwrap();
    assert!(
        crate::db::github::pushes::latest_github_push(db, "req_never_pushed")
            .await
            .unwrap()
            .is_none()
    );

    queue(db, "req_1", Some('a'), t).await;
    let pushing = requests
        .claim_due_github_pushes("push", t, t + 100, 10, &[])
        .await
        .unwrap()
        .remove(0);
    queue_github_branch_deletion(db, REPO, "req_1", t + 1)
        .await
        .unwrap();
    let deletion = crate::db::github::pushes::latest_github_push(db, "req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(deletion.target_oid, None);
    assert_eq!(deletion.destination, destination());
    assert_eq!(deletion.state, GitHubPushState::Queued);
    requests
        .finish_github_push(
            &pushing.id,
            "push",
            scope_domain::requests::GitHubPushResult::Succeeded,
            t + 1,
        )
        .await
        .unwrap()
        .unwrap();

    queue_github_branch_deletion(db, REPO, "req_1", t + 2)
        .await
        .unwrap();
    let running = requests
        .claim_due_github_pushes("claim", t + 2, t + 100, 10, &[])
        .await
        .unwrap();
    assert_eq!(
        running
            .iter()
            .map(|push| (push.id.as_str(), push.target_oid.as_deref(), push.state))
            .collect::<Vec<_>>(),
        [(deletion.id.as_str(), None, GitHubPushState::Running)]
    );
    requests
        .finish_github_push(
            &deletion.id,
            "claim",
            scope_domain::requests::GitHubPushResult::Succeeded,
            t + 3,
        )
        .await
        .unwrap()
        .unwrap();
    queue_github_branch_deletion(db, REPO, "req_1", t + 4)
        .await
        .unwrap();
    let latest = crate::db::github::pushes::latest_github_push(db, "req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.id, deletion.id);
    assert_eq!(latest.state, GitHubPushState::Succeeded);
}
