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
