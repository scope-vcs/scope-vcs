use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0131_dependency_analysis_terminal_failures"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_dependency_analysis_jobs
                    ADD COLUMN terminal_failure boolean NOT NULL DEFAULT FALSE;

                DELETE FROM scope_dependency_reports
                    WHERE NOT (report ? 'affected_source_count');

                ALTER TABLE scope_dependency_analysis_jobs
                    DROP CONSTRAINT scope_dependency_analysis_jobs_values,
                    ADD CONSTRAINT scope_dependency_analysis_jobs_values CHECK (
                        length(btrim(incarnation_id)) > 0
                        AND repo_version > 0
                        AND length(btrim(head_oid)) > 0
                        AND length(btrim(analyzer_version)) BETWEEN 1 AND 200
                        AND attempts >= 0
                        AND next_run_at_unix >= 0
                        AND (lease_generation IS NULL) = (lease_owner IS NULL)
                        AND (lease_generation IS NULL) = (lease_expires_at_unix IS NULL)
                        AND (lease_generation IS NULL OR length(btrim(lease_generation)) > 0)
                        AND (lease_owner IS NULL OR length(btrim(lease_owner)) > 0)
                        AND (lease_expires_at_unix IS NULL OR lease_expires_at_unix >= 0)
                        AND (last_error IS NULL OR length(last_error) BETWEEN 1 AND 2000)
                        AND created_at_unix >= 0
                        AND updated_at_unix >= created_at_unix
                        AND (NOT terminal_failure OR (last_error IS NOT NULL AND lease_generation IS NULL))
                    );
                "#,
            )
            .await?;
        Ok(())
    }
}
