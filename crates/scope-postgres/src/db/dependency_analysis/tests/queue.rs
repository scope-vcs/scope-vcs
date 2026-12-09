use super::*;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

const ORPHAN_ID: &str = "dependency-owner/orphan";

async fn job_count(store: &MetadataStore, repo_id: &str) -> i64 {
    store
        .db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS jobs FROM scope_dependency_analysis_jobs WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "jobs")
        .unwrap()
}

#[tokio::test]
async fn a_job_whose_repository_lost_its_main_head_is_dropped_without_starving_the_queue() {
    let store = seeded_store().await;
    let mut orphan = repository();
    orphan.record.id = ORPHAN_ID.into();
    orphan.record.name = "orphan".into();
    orphan.record.incarnation_id = "repoi_dependency_orphan".into();
    store
        .repositories()
        .replace_repository_for_tests(orphan)
        .await
        .unwrap();
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW, 10)
        .await
        .unwrap();
    for sql in [
        "DELETE FROM scope_git_heads WHERE repo_id = $1",
        "UPDATE scope_dependency_analysis_jobs SET next_run_at_unix = 0 WHERE repo_id = $1",
    ] {
        store
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                [ORPHAN_ID.into()],
            ))
            .await
            .unwrap();
    }
    assert_eq!(job_count(&store, ORPHAN_ID).await, 1);

    assert!(claim_job(&store, "worker-a", NOW, 30).await.is_none());
    assert_eq!(job_count(&store, ORPHAN_ID).await, 0);
    let next = claim_job(&store, "worker-a", NOW, 30).await.unwrap();
    assert_eq!(next.incarnation.repository_id(), REPO_ID);
}

#[tokio::test]
async fn a_native_repository_with_a_leftover_git_head_enqueues_its_native_main() {
    let store = seeded_store().await;
    let native_main = "f".repeat(40);
    for sql in [
        "UPDATE scope_repositories SET vcs_backend = 'native' WHERE id = $1",
        "DELETE FROM scope_dependency_analysis_jobs WHERE repo_id = $1",
    ] {
        store
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                [REPO_ID.into()],
            ))
            .await
            .unwrap();
    }
    store
        .db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq) VALUES ($1, $2, 1)",
            [REPO_ID.into(), native_main.clone().into()],
        ))
        .await
        .unwrap();
    let mut repository = repository();
    repository.record.vcs_backend = VcsBackend::Native;
    assert!(repository.git_head.is_some());

    enqueue_dependency_analysis_for_repository(store.db.as_ref(), &repository, NOW)
        .await
        .unwrap();
    let claim = claim_job(&store, "worker-a", NOW, 30).await.unwrap();
    assert!(claim.native);
    assert_eq!(claim.head_oid, native_main);
}
