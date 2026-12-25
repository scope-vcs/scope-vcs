use super::super::{AdminStore, acquire_aggregate_lock, entities};
use crate::db::sql::{PgConnExt, RowExt};
use crate::error::PostgresError;
use sea_orm::{DatabaseConnection, DatabaseTransaction, EntityTrait, TransactionTrait};
use std::{sync::Arc, time::Duration};

pub struct HeldRemoval {
    tx: DatabaseTransaction,
    pid: i32,
    db: Arc<DatabaseConnection>,
}

impl AdminStore {
    pub async fn hold_request_invitee_removal_for_tests(
        &self,
        request_id: &str,
        user_id: &str,
    ) -> Result<HeldRemoval, PostgresError> {
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "request", request_id).await?;
        entities::request_invitee::Entity::delete_by_id((
            request_id.to_string(),
            user_id.to_string(),
        ))
        .exec(&tx)
        .await?;
        self.held(tx).await
    }

    pub async fn hold_request_attachment_reads_for_tests(
        &self,
    ) -> Result<HeldRemoval, PostgresError> {
        let tx = self.db.begin().await?;
        tx.pg_run(
            "LOCK TABLE scope_request_media_attachments IN ACCESS EXCLUSIVE MODE",
            [],
        )
        .await?;
        self.held(tx).await
    }

    async fn held(&self, tx: DatabaseTransaction) -> Result<HeldRemoval, PostgresError> {
        let pid = tx
            .pg_one("SELECT pg_backend_pid() AS pid", [])
            .await?
            .ok_or_else(|| PostgresError::internal_message("backend pid missing"))?
            .col("pid")?;
        Ok(HeldRemoval {
            tx,
            pid,
            db: Arc::clone(&self.db),
        })
    }
}

impl HeldRemoval {
    pub async fn wait_for_waiter(&self) -> Result<(), PostgresError> {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let waiting = self
                    .db
                    .pg_one(
                        "SELECT pid FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) LIMIT 1",
                        [self.pid.into()],
                    )
                    .await?;
                if waiting.is_some() {
                    return Ok(());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .map_err(|_| PostgresError::internal_message("nothing waited for the held removal"))?
    }

    pub async fn commit(self) -> Result<(), PostgresError> {
        Ok(self.tx.commit().await?)
    }
}
