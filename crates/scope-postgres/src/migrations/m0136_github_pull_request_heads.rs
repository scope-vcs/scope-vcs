use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0136_github_pull_request_heads"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_github_pull_requests
                    ADD COLUMN head_oid character varying,
                    ADD CONSTRAINT scope_github_pull_request_head CHECK (
                        (head_oid IS NULL OR number IS NOT NULL)
                        AND (head_oid IS NULL OR length(head_oid) > 0)
                    );

                UPDATE scope_github_pull_requests
                   SET head_oid = coalesce(merged_head_oid, intent_head_oid)
                 WHERE number IS NOT NULL;
                "#,
            )
            .await?;
        Ok(())
    }
}
