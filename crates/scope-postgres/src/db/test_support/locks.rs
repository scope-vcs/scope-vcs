use crate::{db::AdminStore, error::PostgresError};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};

impl AdminStore {
    pub async fn lock_repository_history_for_tests(
        &self,
    ) -> Result<DatabaseTransaction, PostgresError> {
        self.lock_tables_for_tests(&[
            "scope_logical_commits",
            "scope_file_changes",
            "scope_visibility_change_sets",
            "scope_visibility_changes",
        ])
        .await
    }

    async fn lock_tables_for_tests(
        &self,
        tables: &[&str],
    ) -> Result<DatabaseTransaction, PostgresError> {
        let tx = self.db.begin().await?;
        tx.execute_unprepared(&format!(
            "LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
            tables.join(", ")
        ))
        .await?;
        Ok(tx)
    }
}
