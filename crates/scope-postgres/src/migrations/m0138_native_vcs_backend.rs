use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0138_native_vcs_backend"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_repositories
                    ADD COLUMN vcs_backend TEXT NOT NULL DEFAULT 'git',
                    ADD CONSTRAINT scope_repositories_vcs_backend
                        CHECK (vcs_backend IN ('git', 'native'));

                ALTER TABLE scope_vcs_zone_frontiers
                    ADD COLUMN history_floor_seq BIGINT NOT NULL DEFAULT 0,
                    ADD CONSTRAINT scope_vcs_zone_frontiers_history_floor
                        CHECK (history_floor_seq >= 0 AND history_floor_seq <= head_seq);
                "#,
            )
            .await?;
        Ok(())
    }
}
