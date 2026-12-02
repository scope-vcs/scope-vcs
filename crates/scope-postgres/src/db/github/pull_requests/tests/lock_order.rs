use super::*;
use crate::db::github::pushes::acquire_github_push_lock;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

async fn carrier_row_free(store: &MetadataStore, request_id: &str) -> bool {
    let probe = store.db.begin().await.unwrap();
    let free = probe
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT request_id FROM scope_github_pull_requests
              WHERE request_id = $1 FOR NO KEY UPDATE NOWAIT",
            [request_id.into()],
        ))
        .await
        .is_ok();
    probe.rollback().await.unwrap();
    free
}

#[tokio::test]
async fn ending_a_request_waits_for_its_branch_before_locking_its_carrier() {
    let store = postgres_store();
    connect(&store, true).await;
    let request = submitted_full_view_request(&store, "req_1").await;
    push_succeeds(&store, "req_1", 'a', 10).await;
    let closed = scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
        lifecycle: scope_domain::requests::RequestLifecycle {
            closed_at_unix: Some(20),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 20,
        ..request.stored()
    })
    .unwrap();
    let pushing = store.db.begin().await.unwrap();
    acquire_github_push_lock(&pushing, REPO, &GitHubBranch::Request("req_1".into()))
        .await
        .unwrap();
    let pusher = crate::db::locks::backend_pid(&pushing).await;
    let ending_store = store.clone();
    let ending = tokio::spawn(async move { persist_ended(&ending_store, &closed).await });
    crate::db::locks::wait_for_transaction_waiter(&store, pusher).await;

    assert!(carrier_row_free(&store, "req_1").await);
    pushing.commit().await.unwrap();
    ending.await.unwrap();
    assert_eq!(
        carrier(&store, "req_1").await.unwrap().intent,
        GitHubPullRequestIntent::Close
    );
}
