use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0139_native_vcs_large_scale"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_vcs_pending_slabs (
                    object_key TEXT PRIMARY KEY,
                    repo_id TEXT NOT NULL,
                    incarnation_id TEXT NOT NULL,
                    zone_id TEXT NOT NULL,
                    slab_id TEXT NOT NULL,
                    created_at_unix BIGINT NOT NULL,
                    reclaiming BOOLEAN NOT NULL DEFAULT FALSE,
                    CONSTRAINT scope_vcs_pending_slabs_values CHECK (
                        length(btrim(object_key)) > 0
                        AND length(btrim(repo_id)) > 0
                        AND length(btrim(incarnation_id)) > 0
                        AND length(btrim(zone_id)) > 0
                        AND length(btrim(slab_id)) > 0
                        AND created_at_unix >= 0
                    )
                );

                CREATE INDEX scope_vcs_pending_slabs_created_idx
                    ON scope_vcs_pending_slabs (created_at_unix, repo_id);

                CREATE INDEX scope_vcs_path_versions_object_idx
                    ON scope_vcs_path_versions (repo_id, zone_id, object_id)
                    WHERE object_id IS NOT NULL;

                CREATE INDEX scope_vcs_path_versions_prunable_idx
                    ON scope_vcs_path_versions (repo_id, zone_id, zone_seq)
                    WHERE deleted OR NOT is_latest;

                ALTER TABLE scope_vcs_zone_manifests
                    ADD COLUMN layout TEXT NOT NULL DEFAULT 'whole',
                    ADD COLUMN entry_count BIGINT NOT NULL DEFAULT 0,
                    ALTER COLUMN manifest_bytes DROP NOT NULL;

                UPDATE scope_vcs_zone_manifests
                SET entry_count = (
                    SELECT COALESCE(sum(get_byte(manifest_bytes, 1 + position)::BIGINT
                                        << (8 * position)), 0)
                    FROM generate_series(0, 6) AS position
                )
                WHERE octet_length(manifest_bytes) >= 9;

                ALTER TABLE scope_vcs_zone_manifests
                    ADD CONSTRAINT scope_vcs_zone_manifests_layout CHECK (
                        entry_count >= 0
                        AND (
                            (layout = 'whole' AND manifest_bytes IS NOT NULL)
                            OR (layout = 'chunked' AND manifest_bytes IS NULL)
                        )
                    );

                CREATE TABLE scope_vcs_manifest_chunks (
                    repo_id TEXT NOT NULL,
                    zone_id TEXT NOT NULL,
                    chunk_key TEXT COLLATE "C" NOT NULL,
                    chunk_id TEXT NOT NULL,
                    entry_count BIGINT NOT NULL,
                    chunk_bytes BYTEA NOT NULL,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, zone_id, chunk_key),
                    FOREIGN KEY (repo_id, zone_id)
                        REFERENCES scope_vcs_zone_manifests (repo_id, zone_id) ON DELETE CASCADE,
                    CONSTRAINT scope_vcs_manifest_chunks_values CHECK (
                        length(chunk_id) = 64 AND entry_count >= 0 AND updated_at_unix >= 0
                    )
                );
                "#,
            )
            .await?;
        Ok(())
    }
}
