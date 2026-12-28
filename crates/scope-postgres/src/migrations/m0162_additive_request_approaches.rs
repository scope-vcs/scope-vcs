use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0162_additive_request_approaches"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_request_approaches (
                    request_id character varying PRIMARY KEY
                        REFERENCES scope_requests(id) ON DELETE CASCADE,
                    group_id character varying NOT NULL
                        REFERENCES scope_requests(id) ON DELETE CASCADE
                 );
                 CREATE INDEX idx_scope_request_approaches_group
                    ON scope_request_approaches (group_id, request_id);
                 CREATE TABLE scope_request_sources (
                    request_id character varying NOT NULL
                        REFERENCES scope_requests(id) ON DELETE CASCADE,
                    source_id character varying NOT NULL,
                    revision_id character varying NOT NULL,
                    PRIMARY KEY (request_id, source_id),
                    CHECK (source_id <> request_id),
                    FOREIGN KEY (source_id, revision_id)
                        REFERENCES scope_request_revisions(request_id, id) ON DELETE CASCADE
                 );
                 CREATE INDEX idx_scope_request_sources_revision
                    ON scope_request_sources (source_id, revision_id)",
            )
            .await?;
        Ok(())
    }
}
