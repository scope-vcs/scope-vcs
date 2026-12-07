use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0137_native_vcs_zone_store"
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
                    last_change_id TEXT,
                    last_repo_seq BIGINT NOT NULL DEFAULT 0,
                    policy_digest TEXT NOT NULL DEFAULT '',
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id),
                    CONSTRAINT scope_vcs_zone_frontiers_values CHECK (
                        length(btrim(zone_id)) > 0
                        AND head_seq >= 0
                        AND last_repo_seq >= 0
                        AND updated_at_unix >= 0
                    )
                );

                CREATE TABLE scope_vcs_zone_manifests (
                    repo_id TEXT NOT NULL,
                    zone_id TEXT NOT NULL,
                    manifest_id TEXT NOT NULL,
                    manifest_bytes BYTEA NOT NULL,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id),
                    FOREIGN KEY (repo_id, zone_id)
                        REFERENCES scope_vcs_zone_frontiers (repo_id, zone_id) ON DELETE CASCADE,
                    CONSTRAINT scope_vcs_zone_manifests_values CHECK (
                        length(manifest_id) = 64 AND updated_at_unix >= 0
                    )
                );

                CREATE TABLE scope_vcs_delta_log (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    zone_seq BIGINT NOT NULL,
                    repo_seq BIGINT NOT NULL DEFAULT 0,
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

                CREATE TABLE scope_vcs_path_versions (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    path TEXT NOT NULL,
                    zone_seq BIGINT NOT NULL,
                    mode SMALLINT,
                    object_id TEXT,
                    size_bytes BIGINT,
                    deleted BOOLEAN NOT NULL,
                    is_latest BOOLEAN NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, path, zone_seq),
                    CONSTRAINT scope_vcs_path_versions_values CHECK (
                        zone_seq > 0
                        AND (
                            (deleted AND mode IS NULL AND object_id IS NULL AND size_bytes IS NULL)
                            OR (NOT deleted AND mode IS NOT NULL AND mode IN (0, 1, 2)
                                AND object_id IS NOT NULL AND size_bytes IS NOT NULL
                                AND size_bytes >= 0)
                        )
                    )
                );

                CREATE UNIQUE INDEX scope_vcs_path_versions_latest_idx
                    ON scope_vcs_path_versions (repo_id, zone_id, path) WHERE is_latest;

                CREATE INDEX scope_vcs_path_versions_repo_path_latest_idx
                    ON scope_vcs_path_versions (repo_id, path COLLATE "C")
                    WHERE is_latest AND NOT deleted;

                CREATE INDEX scope_vcs_path_versions_seq_idx
                    ON scope_vcs_path_versions (repo_id, zone_id, zone_seq);

                CREATE TABLE scope_vcs_slabs (
                    repo_id TEXT NOT NULL,
                    incarnation_id TEXT NOT NULL,
                    zone_id TEXT NOT NULL,
                    slab_id TEXT NOT NULL,
                    object_key TEXT NOT NULL,
                    key_version SMALLINT NOT NULL DEFAULT 1,
                    min_seq BIGINT NOT NULL,
                    max_seq BIGINT NOT NULL,
                    compressed_bytes BIGINT NOT NULL,
                    created_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, slab_id),
                    CONSTRAINT scope_vcs_slabs_values CHECK (
                        length(btrim(incarnation_id)) > 0
                        AND key_version > 0 AND min_seq >= 0 AND max_seq >= min_seq
                        AND compressed_bytes >= 0
                    )
                );

                CREATE INDEX scope_vcs_slabs_created_idx
                    ON scope_vcs_slabs (created_at_unix, repo_id, zone_id, slab_id);

                CREATE TABLE scope_vcs_objects (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    zone_id TEXT NOT NULL,
                    object_id TEXT NOT NULL,
                    storage_kind TEXT NOT NULL CHECK (storage_kind IN ('inline', 'slab')),
                    slab_id TEXT,
                    inline_bytes BYTEA,
                    size_bytes BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, object_id),
                    FOREIGN KEY (repo_id, zone_id, slab_id)
                        REFERENCES scope_vcs_slabs (repo_id, zone_id, slab_id),
                    CONSTRAINT scope_vcs_objects_location CHECK (
                        (storage_kind = 'inline' AND inline_bytes IS NOT NULL AND slab_id IS NULL)
                        OR (storage_kind = 'slab' AND slab_id IS NOT NULL AND inline_bytes IS NULL)
                    ),
                    CONSTRAINT scope_vcs_objects_size CHECK (size_bytes >= 0)
                );

                CREATE INDEX scope_vcs_objects_slab_idx
                    ON scope_vcs_objects (repo_id, zone_id, slab_id) WHERE slab_id IS NOT NULL;

                CREATE TABLE scope_vcs_upload_tickets (
                    ticket_id TEXT PRIMARY KEY,
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    view_id TEXT NOT NULL,
                    author_id TEXT NOT NULL,
                    incarnation_id TEXT NOT NULL,
                    policy_digest TEXT NOT NULL,
                    expected_zone_seqs_json JSONB NOT NULL,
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
