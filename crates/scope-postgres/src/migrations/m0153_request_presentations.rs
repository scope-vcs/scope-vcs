use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0153_request_presentations"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Discarding a change deletes its revisions. Keep the original binding in history.
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_request_presentations (
                    request_id text NOT NULL REFERENCES scope_requests(id) ON DELETE CASCADE,
                    version bigint NOT NULL CHECK (version > 0),
                    position bigint NOT NULL CHECK (position > 0),
                    revision_id text,
                    presentation jsonb,
                    actor_user_id text REFERENCES scope_users(id) ON DELETE SET NULL,
                    created_at_unix bigint NOT NULL CHECK (created_at_unix >= 0),
                    PRIMARY KEY (request_id, version)
                );",
            )
            .await?;
        Ok(())
    }
}
