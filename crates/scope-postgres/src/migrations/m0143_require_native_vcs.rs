use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0143_require_native_vcs"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                DO $$
                DECLARE
                    legacy_count BIGINT;
                    legacy_sample TEXT;
                BEGIN
                    SELECT count(*), string_agg(id, ', ' ORDER BY id)
                    INTO legacy_count, legacy_sample
                    FROM (
                        SELECT id FROM scope_repositories
                        WHERE vcs_backend <> 'native'
                        ORDER BY id
                        LIMIT 20
                    ) legacy;
                    IF legacy_count > 0 THEN
                        RAISE EXCEPTION 'm0143_require_native_vcs: % repositories still use the legacy Git backend (%); move them to native Scope VCS with a release that still ships backfill-native before deploying this one',
                            (SELECT count(*) FROM scope_repositories WHERE vcs_backend <> 'native'),
                            legacy_sample
                            USING ERRCODE = 'check_violation';
                    END IF;
                END
                $$;
                "#,
            )
            .await?;
        Ok(())
    }
}
