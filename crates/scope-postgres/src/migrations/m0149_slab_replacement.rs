use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0149_slab_replacement"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE TABLE scope_vcs_slab_maintenance (
                repo_id text NOT NULL,
                incarnation_id text NOT NULL,
                repack boolean NOT NULL DEFAULT false,
                target_key_version smallint CHECK (target_key_version > 0),
                byte_budget bigint NOT NULL DEFAULT 134217728 CHECK (byte_budget BETWEEN 1 AND 134217728),
                delete_retired boolean NOT NULL DEFAULT false,
                backup_hold boolean NOT NULL DEFAULT false,
                halted_on text,
                next_run_at timestamptz NOT NULL DEFAULT now(),
                attempt bigint NOT NULL DEFAULT 0,
                cursor_zone text NOT NULL DEFAULT '',
                cursor_slab text NOT NULL DEFAULT '',
                replaced bigint NOT NULL DEFAULT 0,
                bytes_read bigint NOT NULL DEFAULT 0,
                bytes_written bigint NOT NULL DEFAULT 0,
                bytes_reclaimed bigint NOT NULL DEFAULT 0,
                PRIMARY KEY (repo_id, incarnation_id)
            );
            CREATE INDEX scope_vcs_slab_maintenance_due ON scope_vcs_slab_maintenance (next_run_at)
                WHERE halted_on IS NULL AND (repack OR target_key_version IS NOT NULL);
            CREATE TABLE scope_vcs_retired_slabs (
                LIKE scope_vcs_slabs INCLUDING CONSTRAINTS,
                retired_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                object_ids text[] NOT NULL,
                PRIMARY KEY (repo_id, zone_id, slab_id),
                UNIQUE (object_key)
            );
            CREATE INDEX scope_vcs_retired_slabs_due ON scope_vcs_retired_slabs (retired_at);
            ALTER TABLE scope_vcs_slabs ADD COLUMN checked_objects bigint;"
        ).await?;
        Ok(())
    }
}
