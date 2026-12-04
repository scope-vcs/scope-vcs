use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0134_drop_legacy_dependency_check_tables"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                DROP TABLE scope_dependency_reports;
                DROP TABLE scope_dependency_analyses;

                ALTER TABLE scope_dependency_graphs
                    ADD COLUMN analyzer_version TEXT NOT NULL DEFAULT '',
                    ADD COLUMN unsupported BOOLEAN NOT NULL DEFAULT FALSE;
                "#,
            )
            .await?;
        Ok(())
    }
}
