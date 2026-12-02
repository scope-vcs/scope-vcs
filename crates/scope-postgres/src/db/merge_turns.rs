use super::{
    RepositoryStore,
    generated_ids::{GeneratedIdKind, generate_id},
    locks::{RepositoryLock, acquire_aggregate_lock, lock_repository},
};
use crate::error::PostgresError;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Notify, task::JoinHandle, time::Instant};

const LEASE_SECONDS: i64 = 30;
const LEASE: Duration = Duration::from_secs(LEASE_SECONDS.unsigned_abs());
const HANDOFF_SECONDS: i64 = 2;
const WAITING_SECONDS: i64 = 2;
const RENEWAL_INTERVAL: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_millis(20);
const LAST_RETRY: Duration = Duration::from_millis(500);

#[derive(Clone, Default)]
pub(in crate::db) struct MergeTurnReleases {
    released: Arc<Notify>,
}

pub struct RepositoryMergeTurn {
    db: Arc<DatabaseConnection>,
    releases: MergeTurnReleases,
    repo_id: String,
    lease_id: String,
    held: Arc<AtomicBool>,
    renewal: JoinHandle<()>,
    released: bool,
}

enum LeaseAttempt {
    Acquired,
    Held,
    RepositoryMissing,
}

impl RepositoryMergeTurn {
    pub fn is_held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "release_merge_turn"))]
    pub async fn release(mut self) {
        self.released = true;
        self.renewal.abort();
        if let Err(error) = release_lease(&self.db, &self.repo_id, &self.lease_id).await {
            tracing::warn!(
                error = %error,
                "failed to release repository merge turn; it expires on its own"
            );
        }
        self.releases.released.notify_waiters();
    }

    pub(in crate::db) async fn fence(
        &self,
        tx: &DatabaseTransaction,
        repo_id: &str,
    ) -> Result<(), PostgresError> {
        if repo_id != self.repo_id {
            return Err(PostgresError::internal_message(
                "the merge turn belongs to another repository",
            ));
        }
        let held = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 AS held FROM scope_merge_turn_leases
                  WHERE repo_id = $1 AND lease_id = $2
                    AND lease_until_unix > extract(epoch FROM clock_timestamp())::bigint
                  FOR UPDATE",
                [repo_id.into(), self.lease_id.as_str().into()],
            ))
            .await?
            .is_some();
        if held {
            return Ok(());
        }
        self.held.store(false, Ordering::Release);
        Err(PostgresError::merge_turn_lost(
            "another merge took over this repository's merge turn; retry",
        ))
    }

    #[cfg(test)]
    pub(in crate::db) fn lease_id(&self) -> &str {
        &self.lease_id
    }
}

impl Drop for RepositoryMergeTurn {
    fn drop(&mut self) {
        self.renewal.abort();
        if self.released {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let db = Arc::clone(&self.db);
        let releases = self.releases.clone();
        let repo_id = std::mem::take(&mut self.repo_id);
        let lease_id = std::mem::take(&mut self.lease_id);
        runtime.spawn(async move {
            if let Err(error) = release_lease(&db, &repo_id, &lease_id).await {
                tracing::warn!(
                    error = %error,
                    "failed to release a dropped repository merge turn; it expires on its own"
                );
            }
            releases.released.notify_waiters();
        });
    }
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "acquire_merge_turn"))]
    pub async fn acquire_merge_turn(
        &self,
        repo_id: &str,
    ) -> Result<Option<RepositoryMergeTurn>, PostgresError> {
        if repo_id.trim().is_empty() {
            return Err(PostgresError::internal_message(
                "repository merge turn requires a repository id",
            ));
        }
        let lease_id = generate_id(GeneratedIdKind::MergeTurnLease)?;
        let mut retry = FIRST_RETRY;
        loop {
            let released = self.merge_turn_releases.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            match lease_attempt(&self.db, repo_id, &lease_id).await? {
                LeaseAttempt::Acquired => {
                    let held = Arc::new(AtomicBool::new(true));
                    return Ok(Some(RepositoryMergeTurn {
                        renewal: tokio::spawn(renew(
                            Arc::clone(&self.db),
                            repo_id.to_string(),
                            lease_id.clone(),
                            Arc::clone(&held),
                        )),
                        db: Arc::clone(&self.db),
                        releases: self.merge_turn_releases.clone(),
                        repo_id: repo_id.to_string(),
                        lease_id,
                        held,
                        released: false,
                    }));
                }
                LeaseAttempt::RepositoryMissing => return Ok(None),
                LeaseAttempt::Held => {
                    tokio::select! {
                        () = released => {}
                        () = tokio::time::sleep(retry) => {}
                    }
                    retry = retry.saturating_mul(2).min(LAST_RETRY);
                }
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn merge_turn_waiters_for_tests(
        &self,
        repo_id: &str,
    ) -> Result<usize, PostgresError> {
        let waiting = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT count(*) AS waiting FROM scope_merge_turn_waiters
                  WHERE repo_id = $1 AND waiting_until_unix > extract(epoch FROM now())::bigint",
                [repo_id.into()],
            ))
            .await?
            .ok_or_else(|| PostgresError::internal_message("merge turn waiter count missing"))?
            .try_get::<i64>("", "waiting")?;
        usize::try_from(waiting).map_err(PostgresError::internal)
    }
}

async fn lease_attempt(
    db: &DatabaseConnection,
    repo_id: &str,
    lease_id: &str,
) -> Result<LeaseAttempt, PostgresError> {
    let tx = db.begin().await?;
    lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
    acquire_aggregate_lock(&tx, "merge-turn-queue", repo_id).await?;
    let attempt = attempt_lease(&tx, repo_id, lease_id).await?;
    tx.commit().await?;
    Ok(attempt)
}

async fn attempt_lease(
    tx: &DatabaseTransaction,
    repo_id: &str,
    lease_id: &str,
) -> Result<LeaseAttempt, PostgresError> {
    let repository_exists = tx
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT EXISTS (SELECT 1 FROM scope_repositories WHERE id = $1) AS present",
            [repo_id.into()],
        ))
        .await?
        .ok_or_else(|| {
            PostgresError::internal_message("repository presence check returned no row")
        })?
        .try_get::<bool>("", "present")?;
    if !repository_exists {
        return Ok(LeaseAttempt::RepositoryMissing);
    }
    let handed_over = tx
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE scope_merge_turn_leases
                SET lease_until_unix = extract(epoch FROM now())::bigint + $3
              WHERE repo_id = $1 AND lease_id = $2",
            [repo_id.into(), lease_id.into(), LEASE_SECONDS.into()],
        ))
        .await?
        .rows_affected()
        == 1;
    if !handed_over && !take_lease_in_turn(tx, repo_id, lease_id).await? {
        return Ok(LeaseAttempt::Held);
    }
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "DELETE FROM scope_merge_turn_waiters WHERE repo_id = $1 AND waiter_id = $2",
        [repo_id.into(), lease_id.into()],
    ))
    .await?;
    Ok(LeaseAttempt::Acquired)
}

async fn take_lease_in_turn(
    tx: &DatabaseTransaction,
    repo_id: &str,
    lease_id: &str,
) -> Result<bool, PostgresError> {
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "WITH stale AS (
            DELETE FROM scope_merge_turn_waiters
             WHERE repo_id = $1 AND waiter_id <> $2
               AND waiting_until_unix <= extract(epoch FROM now())::bigint
        )
        INSERT INTO scope_merge_turn_waiters
            (repo_id, waiter_id, queued_at_unix_ms, waiting_until_unix)
        VALUES ($1, $2, (extract(epoch FROM clock_timestamp()) * 1000)::bigint,
                extract(epoch FROM now())::bigint + $3)
        ON CONFLICT (repo_id, waiter_id) DO UPDATE
          SET waiting_until_unix = EXCLUDED.waiting_until_unix",
        [repo_id.into(), lease_id.into(), WAITING_SECONDS.into()],
    ))
    .await?;
    Ok(tx
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO scope_merge_turn_leases (repo_id, lease_id, lease_until_unix)
             SELECT $1, $2, extract(epoch FROM now())::bigint + $3
              WHERE NOT EXISTS (
                    SELECT 1 FROM scope_merge_turn_leases
                     WHERE repo_id = $1
                       AND lease_until_unix > extract(epoch FROM now())::bigint)
                AND NOT EXISTS (
                    SELECT 1 FROM scope_merge_turn_waiters ahead
                      JOIN scope_merge_turn_waiters me
                        ON me.repo_id = ahead.repo_id AND me.waiter_id = $2
                     WHERE ahead.repo_id = $1 AND ahead.waiter_id <> $2
                       AND ahead.waiting_until_unix > extract(epoch FROM now())::bigint
                       AND (ahead.queued_at_unix_ms, ahead.waiter_id)
                           < (me.queued_at_unix_ms, me.waiter_id))
             ON CONFLICT (repo_id) DO UPDATE
               SET lease_id = EXCLUDED.lease_id, lease_until_unix = EXCLUDED.lease_until_unix
               WHERE scope_merge_turn_leases.lease_until_unix
                     <= extract(epoch FROM now())::bigint
             RETURNING lease_id",
            [repo_id.into(), lease_id.into(), LEASE_SECONDS.into()],
        ))
        .await?
        .is_some())
}

async fn renew(
    db: Arc<DatabaseConnection>,
    repo_id: String,
    lease_id: String,
    held: Arc<AtomicBool>,
) {
    let mut interval =
        tokio::time::interval_at(Instant::now() + RENEWAL_INTERVAL, RENEWAL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut renewed_at = Instant::now();
    loop {
        interval.tick().await;
        match db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE scope_merge_turn_leases
                    SET lease_until_unix = extract(epoch FROM now())::bigint + $3
                  WHERE repo_id = $1 AND lease_id = $2",
                [
                    repo_id.as_str().into(),
                    lease_id.as_str().into(),
                    LEASE_SECONDS.into(),
                ],
            ))
            .await
        {
            Ok(renewed) if renewed.rows_affected() == 1 => renewed_at = Instant::now(),
            Ok(_) => {
                tracing::warn!(repo_id, "repository merge turn lease was lost");
                break;
            }
            Err(error) if renewed_at.elapsed() >= LEASE => {
                tracing::warn!(repo_id, error = %error, "repository merge turn lease expired unrenewed");
                break;
            }
            Err(error) => {
                tracing::warn!(repo_id, error = %error, "failed to renew repository merge turn lease");
            }
        }
    }
    held.store(false, Ordering::Release);
}

async fn release_lease(
    db: &DatabaseConnection,
    repo_id: &str,
    lease_id: &str,
) -> Result<(), PostgresError> {
    let tx = db.begin().await?;
    lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
    acquire_aggregate_lock(&tx, "merge-turn-queue", repo_id).await?;
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "WITH stale AS (
            DELETE FROM scope_merge_turn_waiters
             WHERE repo_id = $1 AND waiting_until_unix <= extract(epoch FROM now())::bigint
        ), next AS (
            SELECT waiter_id FROM scope_merge_turn_waiters
             WHERE repo_id = $1 AND waiter_id <> $2
               AND waiting_until_unix > extract(epoch FROM now())::bigint
             ORDER BY queued_at_unix_ms, waiter_id
             LIMIT 1
        ), handed AS (
            UPDATE scope_merge_turn_leases lease
               SET lease_id = next.waiter_id,
                   lease_until_unix = extract(epoch FROM now())::bigint + $3
              FROM next
             WHERE lease.repo_id = $1 AND lease.lease_id = $2
        )
        DELETE FROM scope_merge_turn_leases
         WHERE repo_id = $1 AND lease_id = $2 AND NOT EXISTS (SELECT 1 FROM next)",
        [repo_id.into(), lease_id.into(), HANDOFF_SECONDS.into()],
    ))
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
