use crate::error::PostgresError;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};

const REPOSITORY: &str = "repository";
const REPOSITORY_MAIN: &str = "repository-main";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RepositoryLock {
    Lifecycle,
    Work,
    MainRead,
    MainWrite,
}

#[derive(Clone, Copy)]
enum AdvisoryMode {
    Shared,
    Exclusive,
}

impl AdvisoryMode {
    const fn sql(self) -> &'static str {
        match self {
            Self::Shared => {
                "SELECT pg_advisory_xact_lock_shared(hashtextextended(current_schema() || ':' || $1, 0))"
            }
            Self::Exclusive => {
                "SELECT pg_advisory_xact_lock(hashtextextended(current_schema() || ':' || $1, 0))"
            }
        }
    }
}

pub(super) async fn lock_repository(
    conn: &DatabaseTransaction,
    repo_id: &str,
    lock: RepositoryLock,
) -> Result<(), PostgresError> {
    let (repository, main) = match lock {
        RepositoryLock::Lifecycle => (AdvisoryMode::Exclusive, None),
        RepositoryLock::Work => (AdvisoryMode::Shared, None),
        RepositoryLock::MainRead => (AdvisoryMode::Shared, Some(AdvisoryMode::Shared)),
        RepositoryLock::MainWrite => (AdvisoryMode::Shared, Some(AdvisoryMode::Exclusive)),
    };
    advisory_lock(conn, repository, REPOSITORY, repo_id).await?;
    if let Some(main) = main {
        advisory_lock(conn, main, REPOSITORY_MAIN, repo_id).await?;
    }
    Ok(())
}

pub(super) async fn acquire_aggregate_lock(
    conn: &DatabaseTransaction,
    namespace: &str,
    id: &str,
) -> Result<(), PostgresError> {
    if matches!(namespace, REPOSITORY | REPOSITORY_MAIN) {
        return Err(PostgresError::internal_message(
            "repository locks must be taken with lock_repository",
        ));
    }
    advisory_lock(conn, AdvisoryMode::Exclusive, namespace, id).await
}

async fn advisory_lock(
    conn: &DatabaseTransaction,
    mode: AdvisoryMode,
    namespace: &str,
    id: &str,
) -> Result<(), PostgresError> {
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        mode.sql(),
        [format!("{namespace}:{id}").into()],
    ))
    .await?;
    Ok(())
}

#[cfg(test)]
pub(super) async fn in_transaction<T>(
    db: &sea_orm::DatabaseConnection,
    work: impl AsyncFnOnce(&DatabaseTransaction) -> Result<T, PostgresError>,
) -> Result<T, PostgresError> {
    use sea_orm::TransactionTrait;
    let tx = db.begin().await?;
    let value = work(&tx).await?;
    tx.commit().await?;
    Ok(value)
}

#[cfg(test)]
pub(super) async fn backend_pid(conn: &impl ConnectionTrait) -> i32 {
    conn.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT pg_backend_pid() AS pid",
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", "pid")
    .unwrap()
}

#[cfg(test)]
pub(super) async fn wait_for_transaction_waiter(
    store: &super::MetadataStore,
    blocker_pid: i32,
) -> i32 {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let waiting = store.db.query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pid FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) LIMIT 1",
                [blocker_pid.into()],
            )).await.unwrap();
            if let Some(waiting) = waiting {
                break waiting.try_get::<i32>("", "pid").unwrap();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected a waiter blocked by the held transaction")
}

#[cfg(test)]
pub(super) async fn aggregate_lock_waiting<C: ConnectionTrait>(
    conn: &C,
    namespace: &str,
    id: &str,
) -> Result<bool, PostgresError> {
    conn.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "WITH lock AS (
            SELECT hashtextextended(current_schema() || ':' || $1, 0) AS key
         )
         SELECT EXISTS (
            SELECT 1 FROM pg_locks waiter, lock
            WHERE waiter.locktype = 'advisory' AND NOT waiter.granted
              AND waiter.database = (SELECT oid FROM pg_database WHERE datname = current_database())
              AND waiter.objsubid = 1
              AND waiter.classid::bigint = ((lock.key >> 32) & 4294967295)
              AND waiter.objid::bigint = (lock.key & 4294967295)
         ) AS waiting",
        [format!("{namespace}:{id}").into()],
    ))
    .await?
    .ok_or_else(|| PostgresError::internal_message("advisory lock waiter state missing"))?
    .try_get::<bool>("", "waiting")
    .map_err(PostgresError::internal)
}

#[cfg(test)]
pub(super) async fn wait_for_aggregate_waiter(
    store: &super::MetadataStore,
    namespace: &str,
    id: &str,
) {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while !aggregate_lock_waiting(store.db.as_ref(), namespace, id)
            .await
            .unwrap()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected a waiter blocked on the held aggregate lock");
}

#[cfg(test)]
pub(super) async fn wait_for_advisory_waiter(
    store: &super::MetadataStore,
    namespace: &str,
    id: &str,
) {
    let schema = super::content_fences::current_schema(store.db.as_ref())
        .await
        .unwrap();
    let key =
        sea_orm::sqlx::postgres::PgAdvisoryLock::new(format!("scope:{namespace}:{schema}:{id}"))
            .key()
            .as_bigint()
            .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let waiting = store.db.query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT EXISTS (
                    SELECT 1 FROM pg_locks waiter JOIN pg_locks holder
                      USING (locktype, database, classid, objid, objsubid)
                    WHERE waiter.locktype = 'advisory'
                      AND waiter.database = (SELECT oid FROM pg_database WHERE datname = current_database())
                      AND waiter.classid::bigint = $1 AND waiter.objid::bigint = $2
                      AND waiter.objsubid = 1 AND NOT waiter.granted AND holder.granted
                      AND holder.pid = ANY(pg_blocking_pids(waiter.pid))
                ) AS waiting",
                [((key as u64 >> 32) as i64).into(), ((key as u64 & 0xffffffff) as i64).into()],
            )).await.unwrap().unwrap().try_get::<bool>("", "waiting").unwrap();
            if waiting { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("expected a waiter blocked by the held advisory lock");
}

#[cfg(test)]
mod tests;
