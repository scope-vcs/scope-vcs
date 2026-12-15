use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0153_slab_location_metadata"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE scope_vcs_slabs
                    ADD COLUMN wrapped_key bytea,
                    ADD COLUMN frame_table bytea,
                    ADD CONSTRAINT scope_vcs_slabs_location_metadata CHECK (
                        (wrapped_key IS NULL AND frame_table IS NULL)
                        OR (
                            wrapped_key IS NOT NULL
                            AND octet_length(wrapped_key) = 60
                            AND frame_table IS NOT NULL
                            AND octet_length(frame_table) % 17 = 0
                        )
                    ) NOT VALID;
                ALTER TABLE scope_vcs_objects
                    ADD COLUMN slab_frame_index integer,
                    ADD COLUMN slab_frame_offset integer,
                    ADD CONSTRAINT scope_vcs_objects_frame_location CHECK (
                        (storage_kind = 'inline' AND slab_frame_index IS NULL AND slab_frame_offset IS NULL)
                        OR (
                            storage_kind = 'slab'
                            AND (
                                (slab_frame_index IS NULL AND slab_frame_offset IS NULL)
                                OR (
                                    slab_frame_index IS NOT NULL
                                    AND slab_frame_offset IS NOT NULL
                                    AND slab_frame_index >= 0
                                    AND slab_frame_index <= 16777215
                                    AND slab_frame_offset >= 0
                                )
                            )
                        )
                    ) NOT VALID;",
            )
            .await?;
        Ok(())
    }
}
