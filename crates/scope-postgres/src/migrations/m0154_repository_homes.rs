use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0154_repository_homes"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // NULL personal_user_id denotes the shared history. NULL html records a clear.
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_repository_homes (
                    incarnation_id text NOT NULL REFERENCES scope_repositories(incarnation_id) ON DELETE CASCADE,
                    personal_user_id text REFERENCES scope_users(id) ON DELETE CASCADE,
                    version bigint NOT NULL CHECK (version > 0),
                    html text,
                    actor_user_id text REFERENCES scope_users(id) ON DELETE SET NULL,
                    created_at_unix bigint NOT NULL CHECK (created_at_unix >= 0),
                    UNIQUE NULLS NOT DISTINCT (incarnation_id, personal_user_id, version)
                );
                CREATE INDEX scope_repository_homes_personal_user ON scope_repository_homes (personal_user_id);
                CREATE INDEX scope_repository_homes_actor ON scope_repository_homes (actor_user_id);",
            )
            .await?;
        Ok(())
    }
}
