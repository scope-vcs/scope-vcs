use super::commit::lock_repository;
use crate::{
    db::{
        NativeVcsStore,
        locks::{self, RepositoryLock},
    },
    error::PostgresError,
};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use std::{
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

pub(super) struct LockedTransaction<'a> {
    tx: DatabaseTransaction,
    timing: LockTiming<'a>,
}

struct LockTiming<'a> {
    repo_id: &'a str,
    operation: &'static str,
    started: Instant,
    waiting: Option<Instant>,
    acquired: Option<Instant>,
    outcome: &'static str,
    query_us: Arc<AtomicU64>,
}

impl NativeVcsStore {
    pub(super) async fn begin_locked<'a>(
        &self,
        repo_id: &'a str,
        operation: &'static str,
    ) -> Result<LockedTransaction<'a>, PostgresError> {
        self.begin_locked_with(repo_id, operation, None).await
    }

    pub(super) async fn begin_locked_with<'a>(
        &self,
        repo_id: &'a str,
        operation: &'static str,
        access: Option<RepositoryLock>,
    ) -> Result<LockedTransaction<'a>, PostgresError> {
        let mut db = self.db.as_ref().clone();
        let query_us = Arc::new(AtomicU64::new(0));
        let elapsed = query_us.clone();
        db.set_metric_callback(move |query| {
            elapsed.fetch_add(query.elapsed.as_micros() as u64, Ordering::Relaxed);
        });
        let mut timing = LockTiming {
            repo_id,
            operation,
            started: Instant::now(),
            waiting: None,
            acquired: None,
            outcome: "cancelled_begin",
            query_us,
        };
        let tx = db
            .begin()
            .await
            .inspect_err(|_| timing.outcome = "begin_failed")?;
        timing.waiting = Some(Instant::now());
        timing.outcome = "cancelled_waiting";
        if let Some(access) = access {
            locks::lock_repository(&tx, repo_id, access).await?;
        }
        lock_repository(&tx, repo_id)
            .await
            .inspect_err(|_| timing.outcome = "lock_failed")?;
        timing.acquired = Some(Instant::now());
        timing.outcome = "aborted";
        timing.query_us.store(0, Ordering::Relaxed);
        Ok(LockedTransaction { tx, timing })
    }
}

impl Deref for LockedTransaction<'_> {
    type Target = DatabaseTransaction;

    fn deref(&self) -> &Self::Target {
        &self.tx
    }
}

impl LockedTransaction<'_> {
    pub(super) async fn commit(mut self) -> Result<(), PostgresError> {
        self.timing.outcome = "unknown";
        self.tx.commit().await?;
        self.timing.outcome = "committed";
        Ok(())
    }
}

impl Drop for LockTiming<'_> {
    fn drop(&mut self) {
        let finished = Instant::now();
        tracing::info!(
            repo_id = self.repo_id,
            operation = self.operation,
            outcome = self.outcome,
            begin_us = (self.waiting.unwrap_or(finished) - self.started).as_micros(),
            wait_us = self
                .waiting
                .map(|time| (self.acquired.unwrap_or(finished) - time).as_micros()),
            hold_us = self.acquired.map(|time| (finished - time).as_micros()),
            query_us = self.acquired.map(|_| self.query_us.load(Ordering::Relaxed)),
            "native VCS repository lock timing"
        );
    }
}
