use super::*;
use crate::db::{MetadataStore, TestDatabaseTarget};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use std::time::Duration;

fn store() -> MetadataStore {
    MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap()
}

async fn holding(
    store: &MetadataStore,
    repo_id: &str,
    lock: RepositoryLock,
) -> DatabaseTransaction {
    let tx = store.db.begin().await.unwrap();
    lock_repository(&tx, repo_id, lock).await.unwrap();
    tx
}

async fn commits_without_waiting(store: &MetadataStore, repo_id: &str, lock: RepositoryLock) {
    let tx = tokio::time::timeout(Duration::from_secs(10), holding(store, repo_id, lock))
        .await
        .unwrap_or_else(|_| panic!("{lock:?} on {repo_id} must not wait"));
    tx.commit().await.unwrap();
}

fn spawn_holding(
    store: &MetadataStore,
    repo_id: &str,
    lock: RepositoryLock,
) -> tokio::task::JoinHandle<DatabaseTransaction> {
    let store = store.clone();
    let repo_id = repo_id.to_string();
    tokio::spawn(async move { holding(&store, &repo_id, lock).await })
}

#[tokio::test]
async fn aggregate_locks_serialize_same_key_without_blocking_other_keys() {
    let store = store();
    let held = store.db.begin().await.unwrap();
    acquire_aggregate_lock(&held, "request", "req_one")
        .await
        .unwrap();

    let other_store = store.clone();
    tokio::time::timeout(Duration::from_secs(10), async move {
        let tx = other_store.db.begin().await.unwrap();
        acquire_aggregate_lock(&tx, "request", "req_two")
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await
    .expect("a different aggregate key must not wait");

    let same_store = store.clone();
    let same = tokio::spawn(async move {
        let tx = same_store.db.begin().await.unwrap();
        acquire_aggregate_lock(&tx, "request", "req_one")
            .await
            .unwrap();
        tx.commit().await.unwrap();
    });
    wait_for_aggregate_waiter(&store, "request", "req_one").await;
    assert!(
        !same.is_finished(),
        "same-key writer bypassed the advisory lock"
    );
    held.commit().await.unwrap();
    same.await.unwrap();
}

#[tokio::test]
async fn aggregate_locks_belong_to_their_schema() {
    let store = store();
    let held = store.db.begin().await.unwrap();
    acquire_aggregate_lock(&held, "request", "req_one")
        .await
        .unwrap();
    let other_schema = store.db.begin().await.unwrap();
    other_schema
        .execute_unprepared(
            "CREATE SCHEMA scope_lock_neighbor; SET LOCAL search_path TO scope_lock_neighbor",
        )
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        acquire_aggregate_lock(&other_schema, "request", "req_one"),
    )
    .await
    .expect("the same aggregate in another schema must not wait")
    .unwrap();
    other_schema.rollback().await.unwrap();
    held.rollback().await.unwrap();
}

#[tokio::test]
async fn repository_locks_are_not_taken_as_plain_aggregates() {
    let store = store();
    let tx = store.db.begin().await.unwrap();
    for namespace in [REPOSITORY, REPOSITORY_MAIN] {
        assert!(
            acquire_aggregate_lock(&tx, namespace, "owner/repo")
                .await
                .is_err()
        );
    }
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn repository_work_proceeds_while_main_is_written() {
    let store = store();
    let main = holding(&store, "owner/repo", RepositoryLock::MainWrite).await;

    commits_without_waiting(&store, "owner/repo", RepositoryLock::Work).await;
    let request = tokio::time::timeout(Duration::from_secs(10), async {
        let tx = holding(&store, "owner/repo", RepositoryLock::Work).await;
        acquire_aggregate_lock(&tx, "request", "req_1")
            .await
            .unwrap();
        tx
    })
    .await
    .expect("request work must not wait for a main write");
    request.commit().await.unwrap();
    commits_without_waiting(&store, "owner/other", RepositoryLock::MainWrite).await;

    main.commit().await.unwrap();
}

#[tokio::test]
async fn main_writes_exclude_main_readers_and_other_main_writers() {
    let store = store();
    for waiting in [RepositoryLock::MainRead, RepositoryLock::MainWrite] {
        let main = holding(&store, "owner/repo", RepositoryLock::MainWrite).await;
        let waiter = spawn_holding(&store, "owner/repo", waiting);
        wait_for_aggregate_waiter(&store, REPOSITORY_MAIN, "owner/repo").await;
        assert!(!waiter.is_finished(), "{waiting:?} bypassed a main write");
        main.commit().await.unwrap();
        waiter.await.unwrap().commit().await.unwrap();
    }

    let first_reader = holding(&store, "owner/repo", RepositoryLock::MainRead).await;
    commits_without_waiting(&store, "owner/repo", RepositoryLock::MainRead).await;
    first_reader.commit().await.unwrap();
}

#[tokio::test]
async fn a_lifecycle_change_waits_for_main_and_request_work_and_fences_later_work() {
    let store = store();
    let main = holding(&store, "owner/repo", RepositoryLock::MainWrite).await;
    let work = holding(&store, "owner/repo", RepositoryLock::Work).await;
    acquire_aggregate_lock(&work, "request", "req_1")
        .await
        .unwrap();

    let lifecycle = spawn_holding(&store, "owner/repo", RepositoryLock::Lifecycle);
    wait_for_aggregate_waiter(&store, REPOSITORY, "owner/repo").await;
    let later_work = spawn_holding(&store, "owner/repo", RepositoryLock::Work);
    tokio::task::yield_now().await;

    main.commit().await.unwrap();
    assert!(
        !lifecycle.is_finished(),
        "lifecycle bypassed in-flight request work"
    );
    work.commit().await.unwrap();
    let lifecycle = tokio::time::timeout(Duration::from_secs(60), lifecycle)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !later_work.is_finished(),
        "work queued behind a lifecycle change must wait for it"
    );
    lifecycle.commit().await.unwrap();
    later_work.await.unwrap().commit().await.unwrap();
}
