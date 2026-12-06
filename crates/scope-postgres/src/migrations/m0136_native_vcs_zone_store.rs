use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0136_native_vcs_zone_store"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_vcs_zone_frontiers (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    head_seq BIGINT NOT NULL DEFAULT 0,
                    manifest_id TEXT,
                    manifest_bytes BYTEA,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id),
                    CONSTRAINT scope_vcs_zone_frontiers_values CHECK (
                        length(btrim(zone_id)) > 0
                        AND head_seq >= 0
                        AND updated_at_unix >= 0
                        AND (manifest_id IS NULL) = (manifest_bytes IS NULL)
                    )
                );

                CREATE TABLE scope_vcs_delta_log (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    zone_seq BIGINT NOT NULL,
                    change_id TEXT NOT NULL,
                    parent_seq BIGINT NOT NULL,
                    author_id TEXT NOT NULL,
                    message TEXT NOT NULL,
                    occurred_at_unix BIGINT NOT NULL,
                    ops_json JSONB NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, zone_seq),
                    CONSTRAINT scope_vcs_delta_log_values CHECK (
                        zone_seq > 0
                        AND parent_seq = zone_seq - 1
                        AND length(btrim(change_id)) > 0
                        AND jsonb_typeof(ops_json) = 'array'
                    )
                );

                CREATE INDEX idx_scope_vcs_delta_log_change
                    ON scope_vcs_delta_log (repo_id, change_id);

                CREATE TABLE scope_vcs_path_last_seq (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    path TEXT NOT NULL,
                    last_seq BIGINT NOT NULL,
                    mode TEXT NOT NULL,
                    object_id TEXT NOT NULL,
                    size_bytes BIGINT NOT NULL,
                    deleted BOOLEAN NOT NULL DEFAULT FALSE,
                    PRIMARY KEY (repo_id, zone_id, path),
                    CONSTRAINT scope_vcs_path_last_seq_values CHECK (
                        last_seq > 0 AND size_bytes >= 0
                    )
                );

                CREATE TABLE scope_vcs_slabs (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    slab_id TEXT NOT NULL,
                    object_key TEXT NOT NULL,
                    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('published', 'draft')),
                    min_seq BIGINT NOT NULL,
                    max_seq BIGINT NOT NULL,
                    compressed_bytes BIGINT NOT NULL,
                    created_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, slab_id),
                    CONSTRAINT scope_vcs_slabs_values CHECK (
                        min_seq >= 0 AND max_seq >= min_seq AND compressed_bytes >= 0
                    )
                );

                CREATE TABLE scope_vcs_objects (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    object_id TEXT NOT NULL,
                    storage_kind TEXT NOT NULL CHECK (storage_kind IN ('inline', 'slab')),
                    slab_id TEXT,
                    inline_bytes BYTEA,
                    size_bytes BIGINT NOT NULL,
                    published BOOLEAN NOT NULL DEFAULT FALSE,
                    PRIMARY KEY (repo_id, zone_id, object_id),
                    CONSTRAINT scope_vcs_objects_location CHECK (
                        (storage_kind = 'inline' AND inline_bytes IS NOT NULL AND slab_id IS NULL)
                        OR (storage_kind = 'slab' AND slab_id IS NOT NULL AND inline_bytes IS NULL)
                    ),
                    CONSTRAINT scope_vcs_objects_size CHECK (size_bytes >= 0)
                );

                CREATE TABLE scope_vcs_changes (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    change_id TEXT NOT NULL,
                    parent_change_id TEXT,
                    author_id TEXT NOT NULL,
                    message TEXT NOT NULL,
                    occurred_at_unix BIGINT NOT NULL,
                    zone_heads_json JSONB NOT NULL,
                    PRIMARY KEY (repo_id, change_id),
                    CONSTRAINT scope_vcs_changes_values CHECK (
                        jsonb_typeof(zone_heads_json) = 'object'
                    )
                );

                CREATE TABLE scope_vcs_upload_tickets (
                    ticket_id TEXT PRIMARY KEY,
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    view_id TEXT NOT NULL,
                    author_id TEXT NOT NULL,
                    base_change_id TEXT,
                    expected_zone_seqs_json JSONB NOT NULL,
                    missing_objects_json JSONB NOT NULL,
                    expires_at_unix BIGINT NOT NULL
                );

                CREATE INDEX idx_scope_vcs_upload_tickets_expiry
                    ON scope_vcs_upload_tickets (expires_at_unix);
                "#,
            )
            .await?;
        Ok(())
    }
}
