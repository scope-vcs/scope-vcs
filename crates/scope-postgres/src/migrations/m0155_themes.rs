use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0155_themes"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Account themes have no repository. Shared themes have no personal user.
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_themes (
                    incarnation_id text REFERENCES scope_repositories(incarnation_id) ON DELETE CASCADE,
                    personal_user_id text REFERENCES scope_users(id) ON DELETE CASCADE,
                    version bigint NOT NULL CHECK (version > 0),
                    theme text,
                    actor_user_id text REFERENCES scope_users(id) ON DELETE SET NULL,
                    created_at_unix bigint NOT NULL CHECK (created_at_unix >= 0),
                    CHECK (incarnation_id IS NOT NULL OR personal_user_id IS NOT NULL),
                    UNIQUE NULLS NOT DISTINCT (incarnation_id, personal_user_id, version)
                );
                CREATE INDEX scope_themes_personal_user ON scope_themes (personal_user_id);
                CREATE INDEX scope_themes_actor ON scope_themes (actor_user_id);",
            )
            .await?;
        Ok(())
    }
}
