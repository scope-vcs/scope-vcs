use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0140_native_vcs_requests"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_vcs_request_revisions (
                    revision_id TEXT PRIMARY KEY
                        REFERENCES scope_request_revisions (id) ON DELETE CASCADE,
                    repo_id TEXT NOT NULL REFERENCES scope_repositories (id) ON DELETE CASCADE,
                    request_id TEXT NOT NULL REFERENCES scope_requests (id) ON DELETE CASCADE,
                    head_oid TEXT NOT NULL CHECK (char_length(head_oid) = 40),
                    base_zone_seqs_json JSONB NOT NULL,
                    ops_json JSONB NOT NULL,
                    base_ops_json JSONB NOT NULL DEFAULT '{}'::jsonb,
                    message TEXT NOT NULL DEFAULT '',
                    created_at_unix BIGINT NOT NULL CHECK (created_at_unix >= 0)
                );

                CREATE INDEX scope_vcs_request_revisions_request_idx
                    ON scope_vcs_request_revisions (request_id, created_at_unix DESC);

                CREATE TABLE scope_vcs_request_objects (
                    revision_id TEXT NOT NULL
                        REFERENCES scope_vcs_request_revisions (revision_id) ON DELETE CASCADE,
                    repo_id TEXT NOT NULL REFERENCES scope_repositories (id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    object_id TEXT NOT NULL CHECK (char_length(object_id) = 64),
                    PRIMARY KEY (revision_id, zone_id, object_id)
                );

                CREATE INDEX scope_vcs_request_objects_object_idx
                    ON scope_vcs_request_objects (repo_id, zone_id, object_id);
                "#,
            )
            .await?;
        Ok(())
    }
}
