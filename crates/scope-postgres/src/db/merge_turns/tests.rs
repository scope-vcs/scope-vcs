use super::{LeaseAttempt, lease_attempt, release_lease};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{
    MetadataStore, RepositoryMergeTurn, RepositoryStore,
    test_support::fixtures::{repository, store_with_repositories, user},
};
use scope_domain::views::ZoneId;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use std::time::Duration;

const MORE_REPOSITORIES_THAN_THE_OLD_SESSION_POOL: usize = 24;

fn store_with_named_repositories(names: &[String]) -> MetadataStore {
    let owner = user("user_owner", "owner");
    store_with_repositories(
        names
            .iter()
            .map(|name| repository(&owner, name, ZoneId::parse("private").unwrap())),
    )
}

async fn acquired(repositories: &RepositoryStore, repo_id: &str) -> RepositoryMergeTurn {
    tokio::time::timeout(
        Duration::from_secs(10),
        repositories.acquire_merge_turn(repo_id),
    )
    .await
    .unwrap_or_else(|_| panic!("the merge turn of {repo_id} must be free"))
    .unwrap()
    .expect("the repository exists")
}

async fn held_lease(store: &MetadataStore, repo_id: &str) -> Option<String> {
    store
        .db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT lease_id FROM scope_merge_turn_leases WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await
        .unwrap()
        .map(|row| row.try_get::<String>("", "lease_id").unwrap())
}

async fn expire(store: &MetadataStore, repo_id: &str) {
    store
        .db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE scope_merge_turn_leases
                SET lease_until_unix = extract(epoch FROM now())::bigint - 1
              WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await
        .unwrap();
}

async fn backend_sessions(store: &MetadataStore) -> i64 {
    store
        .db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS sessions FROM pg_stat_activity
              WHERE datname = current_database() AND backend_type = 'client backend'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "sessions")
        .unwrap()
}

async fn contend(
    repositories: &RepositoryStore,
    repo_id: &str,
) -> tokio::task::JoinHandle<RepositoryMergeTurn> {
    let waiters = repositories
        .merge_turn_waiters_for_tests(repo_id)
        .await
        .unwrap();
    let contender = repositories.clone();
    let contended = repo_id.to_string();
    let waiting = tokio::spawn(async move {
        contender
            .acquire_merge_turn(&contended)
            .await
            .unwrap()
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while repositories
            .merge_turn_waiters_for_tests(repo_id)
            .await
            .unwrap()
            <= waiters
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the contender must queue behind the held merge turn");
    waiting
}

#[tokio::test]
async fn many_repositories_hold_merge_turns_at_once_without_holding_sessions() {
    let names = (0..MORE_REPOSITORIES_THAN_THE_OLD_SESSION_POOL)
        .map(|index| format!("repo-{index}"))
        .collect::<Vec<_>>();
    let store = store_with_named_repositories(&names);
    let repositories = store.repositories();

    let mut turns = Vec::new();
    for name in &names {
        turns.push(acquired(&repositories, &format!("owner/{name}")).await);
    }

    assert!(
        backend_sessions(&store).await < i64::try_from(turns.len()).unwrap(),
        "held merge turns must not keep Postgres sessions open"
    );
    for (name, turn) in names.iter().zip(&turns) {
        assert_eq!(
            held_lease(&store, &format!("owner/{name}"))
                .await
                .as_deref(),
            Some(turn.lease_id())
        );
    }
    for turn in turns {
        turn.release().await;
    }
    for name in &names {
        assert_eq!(held_lease(&store, &format!("owner/{name}")).await, None);
    }
}

#[tokio::test]
async fn merge_turns_of_one_repository_are_taken_one_at_a_time() {
    let store = store_with_named_repositories(&["one".to_string(), "two".to_string()]);
    let repositories = store.repositories();
    let first = acquired(&repositories, "owner/one").await;
    let other = acquired(&repositories, "owner/two").await;

    let mut waiting = contend(&repositories, "owner/one").await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut waiting)
            .await
            .is_err(),
        "a held merge turn admitted a second merge"
    );

    first.release().await;
    let second = tokio::time::timeout(Duration::from_secs(60), waiting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        held_lease(&store, "owner/one").await.as_deref(),
        Some(second.lease_id())
    );
    second.release().await;
    other.release().await;
}

#[tokio::test]
async fn an_expired_merge_turn_is_taken_over_and_its_late_release_keeps_the_new_holder() {
    let store = store_with_named_repositories(&["repo".to_string()]);
    let repositories = store.repositories();
    let stale = acquired(&repositories, "owner/repo").await;
    expire(&store, "owner/repo").await;

    let current = acquired(&repositories, "owner/repo").await;
    assert_ne!(stale.lease_id(), current.lease_id());
    stale.release().await;

    assert_eq!(
        held_lease(&store, "owner/repo").await.as_deref(),
        Some(current.lease_id())
    );
    current.release().await;
    assert_eq!(held_lease(&store, "owner/repo").await, None);
}

async fn attempt(store: &MetadataStore, replica: &str) -> LeaseAttempt {
    lease_attempt(store.db.as_ref(), "owner/repo", replica)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_released_merge_turn_goes_to_the_longest_waiting_replica_before_its_releaser() {
    let store = store_with_named_repositories(&["repo".to_string()]);
    assert!(matches!(
        attempt(&store, "releaser").await,
        LeaseAttempt::Acquired
    ));
    assert!(matches!(attempt(&store, "first").await, LeaseAttempt::Held));
    assert!(matches!(
        attempt(&store, "second").await,
        LeaseAttempt::Held
    ));

    release_lease(store.db.as_ref(), "owner/repo", "releaser")
        .await
        .unwrap();
    assert!(matches!(
        attempt(&store, "releaser").await,
        LeaseAttempt::Held
    ));
    assert!(matches!(
        attempt(&store, "second").await,
        LeaseAttempt::Held
    ));
    assert!(matches!(
        attempt(&store, "first").await,
        LeaseAttempt::Acquired
    ));

    release_lease(store.db.as_ref(), "owner/repo", "first")
        .await
        .unwrap();
    assert!(matches!(attempt(&store, "first").await, LeaseAttempt::Held));
    assert!(matches!(
        attempt(&store, "releaser").await,
        LeaseAttempt::Held
    ));
    assert!(matches!(
        attempt(&store, "second").await,
        LeaseAttempt::Acquired
    ));

    release_lease(store.db.as_ref(), "owner/repo", "second")
        .await
        .unwrap();
    assert!(matches!(
        attempt(&store, "releaser").await,
        LeaseAttempt::Acquired
    ));
}

#[tokio::test]
async fn a_dropped_merge_turn_frees_the_repository() {
    let store = store_with_named_repositories(&["repo".to_string()]);
    let repositories = store.repositories();
    drop(acquired(&repositories, "owner/repo").await);
    tokio::time::timeout(Duration::from_secs(60), async {
        while held_lease(&store, "owner/repo").await.is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a dropped merge turn must delete its lease");
    acquired(&repositories, "owner/repo").await.release().await;
}

#[tokio::test]
async fn a_missing_repository_has_no_merge_turn() {
    let store = store_with_named_repositories(&[]);
    assert!(
        store
            .repositories()
            .acquire_merge_turn("owner/missing")
            .await
            .unwrap()
            .is_none()
    );
}

async fn queued(store: &MetadataStore, waiter: &str) -> bool {
    store
        .db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 AS queued FROM scope_merge_turn_waiters
              WHERE repo_id = 'owner/repo' AND waiter_id = $1",
            [waiter.into()],
        ))
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
async fn an_expired_handoff_goes_to_the_next_live_waiter_and_prunes_the_dead_one() {
    let store = store_with_named_repositories(&["repo".to_string()]);
    assert!(matches!(
        attempt(&store, "holder").await,
        LeaseAttempt::Acquired
    ));
    assert!(matches!(attempt(&store, "dead").await, LeaseAttempt::Held));
    assert!(matches!(attempt(&store, "next").await, LeaseAttempt::Held));
    release_lease(store.db.as_ref(), "owner/repo", "holder")
        .await
        .unwrap();
    assert_eq!(
        held_lease(&store, "owner/repo").await.as_deref(),
        Some("dead")
    );
    store
        .db
        .execute_unprepared(
            "UPDATE scope_merge_turn_leases
                SET lease_until_unix = extract(epoch FROM now())::bigint - 1;
             UPDATE scope_merge_turn_waiters
                SET waiting_until_unix = extract(epoch FROM now())::bigint
                    + CASE waiter_id WHEN 'dead' THEN -1 ELSE 60 END",
        )
        .await
        .unwrap();

    assert!(matches!(
        attempt(&store, "newcomer").await,
        LeaseAttempt::Held
    ));
    assert!(!queued(&store, "dead").await);
    assert!(queued(&store, "newcomer").await);
    assert!(matches!(
        attempt(&store, "next").await,
        LeaseAttempt::Acquired
    ));
    assert!(!queued(&store, "next").await);
    assert_eq!(
        held_lease(&store, "owner/repo").await.as_deref(),
        Some("next")
    );
}

#[tokio::test]
async fn a_repository_deleted_while_a_merge_turn_is_requested_has_no_merge_turn() {
    let store = store_with_named_repositories(&["repo".to_string()]);
    let deleting = store.db.begin().await.unwrap();
    lock_repository(&deleting, "owner/repo", RepositoryLock::Lifecycle)
        .await
        .unwrap();
    let deleter = crate::db::locks::backend_pid(&deleting).await;
    let repositories = store.repositories();
    let requesting =
        tokio::spawn(async move { repositories.acquire_merge_turn("owner/repo").await });
    crate::db::locks::wait_for_transaction_waiter(&store, deleter).await;
    deleting
        .execute_unprepared("DELETE FROM scope_repositories WHERE id = 'owner/repo'")
        .await
        .unwrap();
    deleting.commit().await.unwrap();

    assert!(requesting.await.unwrap().unwrap().is_none());
}
