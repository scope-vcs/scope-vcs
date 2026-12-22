use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0156_visibility_requests"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_visibility_requests (
                    id text PRIMARY KEY,
                    incarnation_id text NOT NULL REFERENCES scope_repositories(incarnation_id) ON DELETE CASCADE,
                    base_version bigint NOT NULL,
                    author_id text REFERENCES scope_users(id) ON DELETE SET NULL,
                    created_at_unix bigint NOT NULL,
                    proposal jsonb NOT NULL,
                    approved boolean,
                    reviewer_id text REFERENCES scope_users(id) ON DELETE SET NULL,
                    decided_at_unix bigint,
                    CHECK ((approved IS NULL) = (decided_at_unix IS NULL))
                );
                CREATE INDEX scope_visibility_requests_recent ON scope_visibility_requests
                    (incarnation_id, created_at_unix DESC, id DESC);
                CREATE INDEX scope_visibility_requests_author ON scope_visibility_requests (author_id);
                CREATE INDEX scope_visibility_requests_reviewer ON scope_visibility_requests (reviewer_id);",
            )
            .await?;
        Ok(())
    }
}
