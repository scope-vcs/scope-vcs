use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0136_request_merged_onto_main"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_requests
                    ADD COLUMN merged_onto_main_oid character varying,
                    ADD CONSTRAINT scope_request_merged_onto_main CHECK (
                        merged_onto_main_oid IS NULL
                        OR (
                            merged_main_oid IS NOT NULL
                            AND length(merged_onto_main_oid) > 0
                            AND merged_onto_main_oid <> merged_main_oid
                        )
                    );
                "#,
            )
            .await?;
        Ok(())
    }
}
