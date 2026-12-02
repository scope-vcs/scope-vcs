use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0125_github_issue_import_counts"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_github_issue_imports
                    DROP CONSTRAINT scope_github_issue_import_values,
                    ADD COLUMN skipped_count integer;

                UPDATE scope_github_issue_imports
                   SET skipped_count = jsonb_array_length(skipped_issues);

                ALTER TABLE scope_github_issue_imports
                    ALTER COLUMN skipped_count SET NOT NULL,
                    DROP COLUMN skipped_issues,
                    DROP COLUMN read_through_created_at_unix,
                    DROP COLUMN read_through_issue_number,
                    ADD CONSTRAINT scope_github_issue_import_values CHECK (
                        github_repository_id > 0
                        AND length(view_id) > 0
                        AND state IN ('queued', 'running', 'succeeded', 'failed')
                        AND (state = 'running') = (lease_until_unix IS NOT NULL)
                        AND (state = 'running') = (claim_token IS NOT NULL)
                        AND (state IN ('succeeded', 'failed')) = (finished_at_unix IS NOT NULL)
                        AND (state <> 'failed' OR last_error IS NOT NULL)
                        AND (state <> 'succeeded' OR last_error IS NULL)
                        AND attempts >= 0
                        AND imported_count >= 0
                        AND already_imported_count >= 0
                        AND skipped_count >= 0
                        AND next_attempt_at_unix >= 0
                        AND queued_at_unix >= 0
                        AND (finished_at_unix IS NULL OR finished_at_unix >= queued_at_unix)
                    );
                "#,
            )
            .await?;
        Ok(())
    }
}
