use super::{
    GitHubCheckCommit, TestDatabaseTarget,
    connection::{PING_AFTER_IDLE, begin_metadata_read_snapshot, connect_writer_database},
    requests::tests::postgres_store,
};
use crate::db::sql::RowExt;
use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
use sqlx::{Connection, PgConnection, PgPool};
use std::{future::poll_fn, sync::Arc, task::Poll, time::Duration};

#[tokio::test]
async fn cancelled_begin_cannot_roll_back_the_next_borrowers_check_read() {
    let mut store = postgres_store();
    let observer = Arc::clone(&store.db);
    let schema = observer
        .query_one_raw(Statement::from_string(
            observer.get_database_backend(),
            "SELECT current_schema() AS name".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .col::<String>("name")
        .unwrap();
    let options = observer.get_postgres_connection_pool().connect_options();
    let db = connect_writer_database(
        (*options).clone().options([("search_path", schema)]),
        1,
        PING_AFTER_IDLE,
    )
    .await
    .unwrap();
    let pool = db.get_postgres_connection_pool().clone();
    store.db = Arc::new(db);
    let commit = GitHubCheckCommit {
        repo_id: "owner/repo".into(),
        github_repository_id: 42,
        commit_oid: "a".repeat(40),
    };
    let requests = store.requests();
    assert_eq!(requests.start_github_check_read(&commit).await.unwrap(), 1);

    let blocker = observer.begin().await.unwrap();
    blocker
        .execute_unprepared(
            "SELECT pg_advisory_xact_lock(hashtextextended(current_database(), 73))",
        )
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let original_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let mut begin = Box::pin(connection.begin_with(
        "BEGIN; SELECT pg_advisory_xact_lock(hashtextextended(current_database(), 73))",
    ));
    assert!(poll_fn(|cx| Poll::Ready(begin.as_mut().poll(cx).is_pending())).await);
    drop(begin);
    drop(connection);
    blocker.commit().await.unwrap();

    let reused_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(reused_pid, original_pid);
    let read = requests.start_github_check_read(&commit).await.unwrap();
    assert_eq!(read, 2);
    let visible_read = observer
        .query_one_raw(Statement::from_string(
            observer.get_database_backend(),
            "SELECT started_reads FROM scope_github_check_refreshes".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .col::<i64>("started_reads")
        .unwrap();
    assert_eq!(visible_read, 2, "a returned read number must be committed");

    let snapshot = begin_metadata_read_snapshot(&store.db).await.unwrap();
    snapshot.commit().await.unwrap();
    assert!(
        requests
            .apply_github_check_read(&commit, read, 100, &[])
            .await
            .unwrap()
            .is_some()
    );
    pool.close().await;
}

#[tokio::test]
async fn a_killed_backend_is_replaced_after_idling_and_costs_one_query_when_hot() {
    let url = TestDatabaseTarget::required()
        .unwrap()
        .schema_database_url();
    let mut admin = PgConnection::connect(&url).await.unwrap();

    let idle = kill_pooled_backend(&url, Duration::from_millis(1), &mut admin).await;
    backend_pid(&idle).await.unwrap();

    let hot = kill_pooled_backend(&url, Duration::MAX, &mut admin).await;
    assert!(backend_pid(&hot).await.is_err());
    backend_pid(&hot).await.unwrap();
}

async fn kill_pooled_backend(
    url: &str,
    ping_after_idle: Duration,
    admin: &mut PgConnection,
) -> PgPool {
    let db = connect_writer_database(url.parse().unwrap(), 1, ping_after_idle)
        .await
        .unwrap();
    let pool = db.get_postgres_connection_pool().clone();
    let pid = backend_pid(&pool).await.unwrap();
    while pool.num_idle() == 0 {
        tokio::task::yield_now().await;
    }
    let killed: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1, 10000)")
        .bind(pid)
        .fetch_one(admin)
        .await
        .unwrap();
    assert!(killed);
    tokio::time::sleep(Duration::from_millis(5)).await;
    pool
}

async fn backend_pid(pool: &PgPool) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(pool)
        .await
}
