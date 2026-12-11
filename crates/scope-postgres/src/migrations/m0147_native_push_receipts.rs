use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0147_native_push_receipts"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_vcs_push_receipts (
                    ticket_id TEXT PRIMARY KEY,
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    incarnation_id TEXT NOT NULL,
                    author_id TEXT NOT NULL,
                    view_id TEXT NOT NULL,
                    policy_digest TEXT NOT NULL,
                    request_digest TEXT NOT NULL,
                    response_json JSONB NOT NULL,
                    retry_until_unix BIGINT NOT NULL
                 );
                 CREATE INDEX idx_scope_vcs_push_receipts_expiry
                    ON scope_vcs_push_receipts (retry_until_unix);
                 CREATE INDEX idx_scope_vcs_push_receipts_repo
                    ON scope_vcs_push_receipts (repo_id);",
            )
            .await?;
        Ok(())
    }
}
