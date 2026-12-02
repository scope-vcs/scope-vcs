use super::*;
use crate::db::locks::{
    acquire_aggregate_lock, backend_pid, lock_repository, wait_for_transaction_waiter,
};

const REPO: &str = "scheduler/repo";

async fn job_generation(store: &MetadataStore) -> Option<i64> {
    entities::git_compaction_job::Entity::find_by_id(REPO)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .map(|job| job.generation)
}

async fn job_row_free(store: &MetadataStore) -> bool {
    let probe = store.db.begin().await.unwrap();
    let free = probe
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT repo_id FROM scope_git_compaction_jobs WHERE repo_id = $1 FOR UPDATE NOWAIT",
            [REPO.into()],
        ))
        .await
        .is_ok();
    probe.rollback().await.unwrap();
    free
}

#[tokio::test]
async fn a_request_revision_enqueues_compaction_as_its_last_lock_beside_a_main_write() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_request_chain(&store, 8).await;
    schedule_git_compaction(store.db.as_ref(), REPO, 10)
        .await
        .unwrap();
    store
        .db
        .execute_unprepared(
            "UPDATE scope_requests SET head_oid = 'rev-9' WHERE id = 'req_compaction'",
        )
        .await
        .unwrap();
    let request = store
        .requests()
        .request_by_id(REQUEST_ID)
        .await
        .unwrap()
        .unwrap();
    let pack = request_pack(9);
    persist_pack(&store, REPO, &pack, false).await;

    let publishing = store.db.begin().await.unwrap();
    lock_repository(&publishing, REPO, RepositoryLock::Work)
        .await
        .unwrap();
    acquire_aggregate_lock(&publishing, "request", REQUEST_ID)
        .await
        .unwrap();
    let due = crate::db::git_segments::register_request_pool_pack(&publishing, &request, &pack, 20)
        .await
        .unwrap();
    let publisher = backend_pid(&publishing).await;
    let main_store = store.clone();
    let landing = tokio::spawn(async move {
        let tx = main_store.db.begin().await?;
        lock_repository(&tx, REPO, RepositoryLock::MainWrite).await?;
        acquire_aggregate_lock(&tx, "request", REQUEST_ID).await?;
        commit_scheduling_git_compaction(tx, REPO, 21).await
    });
    wait_for_transaction_waiter(&store, publisher).await;

    assert!(job_row_free(&store).await);
    due.commit(publishing, 20).await.unwrap();
    landing.await.unwrap().unwrap();

    assert_eq!(job_generation(&store).await, Some(3));
    assert_eq!(request_layout(&store).await.len(), 9);
}

#[tokio::test]
async fn a_refused_chain_leaves_the_rest_of_its_repository_eligible() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_request_chain(&store, 10).await;
    persist_pack(&store, REPO, &main_pack(2, 2), true).await;
    schedule_git_compaction(store.db.as_ref(), REPO, 10)
        .await
        .unwrap();
    let mut claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        claim.candidate.as_ref().unwrap().plan.chain(),
        GitCompactionChain::Main
    );

    store
        .jobs()
        .refuse_git_compaction_candidate(&mut claim, u64::MAX)
        .await
        .unwrap();
    let plan = claim.candidate.as_ref().unwrap().plan.clone();
    assert_eq!(
        plan.chain(),
        GitCompactionChain::Request {
            request_id: REQUEST_ID.to_string(),
            scope: RequestPackScope::Full,
        }
    );
    let replacement = ready_replacement(&store, &plan, "request-after-refusal").await;
    assert!(
        store
            .jobs()
            .replace_pool_packs_with_compaction(REPO, &plan, replacement.clone(), 11)
            .await
            .unwrap()
    );
    assert_eq!(request_layout(&store).await, [replacement]);

    store
        .jobs()
        .reselect_git_compaction_candidate(&mut claim, u64::MAX)
        .await
        .unwrap();
    assert!(claim.candidate.is_none());
    assert_eq!(main_layout_of(&store).await.len(), 2);
    store
        .jobs()
        .complete_git_compaction_claim(&claim, 12)
        .await
        .unwrap();
    assert_eq!(job_generation(&store).await, None);
}

async fn main_layout_of(store: &MetadataStore) -> Vec<GitPoolPack> {
    load_main_pool_packs(store.db.as_ref(), REPO).await.unwrap()
}

#[tokio::test]
async fn a_selected_window_that_is_no_longer_contiguous_is_stale() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let initial = seed_request_chain(&store, 9).await;
    schedule_git_compaction(store.db.as_ref(), REPO, 10)
        .await
        .unwrap();
    let plan = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap()
        .candidate
        .unwrap()
        .plan;
    assert_eq!(plan.selected_packs(), initial.as_slice());
    store
        .db
        .execute_unprepared(
            "UPDATE scope_git_pool_packs SET request_position = 100 WHERE id = 'request-pack-3'",
        )
        .await
        .unwrap();
    let reordered = request_layout(&store).await;

    let replacement = ready_replacement(&store, &plan, "request-reordered").await;
    assert!(
        !store
            .jobs()
            .replace_pool_packs_with_compaction(REPO, &plan, replacement, 11)
            .await
            .unwrap()
    );
    assert_eq!(request_layout(&store).await, reordered);
}
