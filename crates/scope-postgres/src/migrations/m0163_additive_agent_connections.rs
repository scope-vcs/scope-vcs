use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0163_additive_agent_connections"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_agent_connections (
                    user_id character varying NOT NULL
                        REFERENCES scope_users(id) ON DELETE CASCADE,
                    client_id character varying NOT NULL,
                    name character varying,
                    last_used_at_unix bigint NOT NULL,
                    revoked_at_unix bigint,
                    PRIMARY KEY (user_id, client_id)
                 )",
            )
            .await?;
        Ok(())
    }
}
