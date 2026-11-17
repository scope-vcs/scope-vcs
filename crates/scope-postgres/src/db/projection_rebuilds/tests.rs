use super::*;
use crate::{
    db::MetadataStore,
    job_trace::test_support::{linked, queued_by},
};
use scope_domain::{account::UserAccount, views::ViewId};

const NOW: u64 = 1_700_000_000;

fn seeded_repository(store: &MetadataStore) -> (String, u64) {
    let owner = UserAccount {
        id: "user_owner".to_string(),
        handle: "owner".to_string(),
        email: "owner@example.com".to_string(),
        email_verified: true,
    };
    let mut catalog = crate::db::CatalogFixture::default();
    let repo = catalog
        .create_repository(&owner, "repo", ViewId::private())
        .unwrap()
        .clone();
    catalog.users.insert(owner.id.clone(), owner);
    store.admin().seed_catalog_for_tests(catalog).unwrap();
    (repo.record.id, repo.record.content_version)
}

async fn projection_count(store: &MetadataStore, repo_id: &str) -> i64 {
    store
        .db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS count FROM scope_projection_read_models WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
}

async fn queued(store: &MetadataStore) -> u64 {
    store
        .jobs()
        .queued_projection_rebuilds_for_tests()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_rebuild_runs_once_for_the_current_content_version_and_links_its_queuing_trace() {
    let target = crate::db::TestDatabaseTarget::required().unwrap();
    let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
    let (repo_id, content_version) = seeded_repository(&store);
    let db = store.db.as_ref();
    crate::db::projection_read_models::reset_live_projection_read_models(db, &repo_id)
        .await
        .unwrap();

    queue_projection_read_model_rebuild(db, &repo_id, content_version + 1, NOW)
        .await
        .unwrap();
    let superseded = store
        .jobs()
        .rebuild_queued_projection_read_models(10, &|| Ok(NOW))
        .await
        .unwrap();
    assert_eq!((superseded.claimed, superseded.completed), (1, 1));
    assert_eq!(projection_count(&store, &repo_id).await, 0);

    for _ in 0..2 {
        queued_by(
            "trace-projection-rebuild",
            queue_projection_read_model_rebuild(db, &repo_id, content_version, NOW),
        )
        .await
        .unwrap();
    }
    assert_eq!(queued(&store).await, 1);
    let rebuilt = store
        .jobs()
        .rebuild_queued_projection_read_models(10, &|| Ok(NOW))
        .await
        .unwrap();

    assert_eq!(
        rebuilt,
        ProjectionRebuildSummary {
            claimed: 1,
            completed: 1,
            failed: 0
        }
    );
    assert!(projection_count(&store, &repo_id).await > 0);
    assert_eq!(queued(&store).await, 0);
    assert!(linked("trace-projection-rebuild"));
}

#[tokio::test]
async fn a_failing_rebuild_backs_off_and_stops_at_the_attempt_limit() {
    let target = crate::db::TestDatabaseTarget::required().unwrap();
    let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
    let (repo_id, content_version) = seeded_repository(&store);
    let db = store.db.as_ref();
    queue_projection_read_model_rebuild(db, &repo_id, content_version, NOW)
        .await
        .unwrap();
    db.execute_unprepared(
        "ALTER TABLE scope_projection_read_models RENAME TO unavailable_projection_read_models",
    )
    .await
    .unwrap();
    let rebuild = |now| {
        let jobs = store.jobs();
        async move {
            jobs.rebuild_queued_projection_read_models(10, &|| Ok(now))
                .await
                .unwrap()
        }
    };

    let clock = std::sync::atomic::AtomicU64::new(NOW);
    let slow_failure = store
        .jobs()
        .rebuild_queued_projection_read_models(1, &|| {
            Ok(clock.fetch_add(100, std::sync::atomic::Ordering::SeqCst))
        })
        .await
        .unwrap();
    assert_eq!(slow_failure.failed, 1);
    assert_eq!(rebuild(NOW + 104).await.claimed, 0);
    assert_eq!(rebuild(NOW + 105).await.failed, 1);

    db.execute_unprepared(
        "UPDATE scope_projection_rebuilds SET attempts = 11, next_attempt_at_unix = 0",
    )
    .await
    .unwrap();
    assert_eq!(rebuild(NOW).await.failed, 1);
    assert_eq!(rebuild(u64::from(u32::MAX)).await.claimed, 0);
    assert_eq!(queued(&store).await, 1);
}

#[tokio::test]
async fn a_claimer_that_lost_the_race_neither_rebuilds_nor_rewrites_the_retry() {
    let target = crate::db::TestDatabaseTarget::required().unwrap();
    let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
    let (repo_id, content_version) = seeded_repository(&store);
    let first = store.db.as_ref();
    let second_store = store.clone();
    let second = second_store.db.as_ref();
    queue_projection_read_model_rebuild(first, &repo_id, content_version, NOW)
        .await
        .unwrap();
    let now = i64::try_from(NOW).unwrap();
    let first_claim = next_due(first, now).await.unwrap().unwrap();
    let second_claim = next_due(second, now).await.unwrap().unwrap();

    postpone(first, &first_claim, 1, "first claimer failed", now)
        .await
        .unwrap();
    crate::db::projection_read_models::reset_live_projection_read_models(first, &repo_id)
        .await
        .unwrap();
    rebuild(second, &second_claim).await.unwrap();
    postpone(
        second,
        &second_claim,
        1,
        "second claimer failed",
        now + 1_000,
    )
    .await
    .unwrap();

    assert_eq!(projection_count(&store, &repo_id).await, 0);
    let retry = first
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT attempts, next_attempt_at_unix, last_error FROM scope_projection_rebuilds",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            retry.try_get::<i64>("", "attempts").unwrap(),
            retry.try_get::<i64>("", "next_attempt_at_unix").unwrap(),
            retry.try_get::<String>("", "last_error").unwrap(),
        ),
        (1, now + 5, "first claimer failed".to_string())
    );
}
