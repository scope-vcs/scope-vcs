use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0129_merge_turn_leases"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_merge_turn_leases (
                    repo_id character varying NOT NULL,
                    lease_id character varying NOT NULL,
                    lease_until_unix bigint NOT NULL,
                    CONSTRAINT scope_merge_turn_leases_pkey PRIMARY KEY (repo_id),
                    CONSTRAINT fk_scope_merge_turn_leases_repo FOREIGN KEY (repo_id)
                        REFERENCES scope_repositories(id) ON DELETE CASCADE
                );
                CREATE TABLE scope_merge_turn_waiters (
                    repo_id character varying NOT NULL,
                    waiter_id character varying NOT NULL,
                    queued_at_unix_ms bigint NOT NULL,
                    waiting_until_unix bigint NOT NULL,
                    CONSTRAINT scope_merge_turn_waiters_pkey PRIMARY KEY (repo_id, waiter_id),
                    CONSTRAINT fk_scope_merge_turn_waiters_repo FOREIGN KEY (repo_id)
                        REFERENCES scope_repositories(id) ON DELETE CASCADE
                );
                DROP TABLE scope_metadata_locks;
                "#,
            )
            .await?;
        Ok(())
    }
}
