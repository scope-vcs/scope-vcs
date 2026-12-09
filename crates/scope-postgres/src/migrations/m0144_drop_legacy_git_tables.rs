use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0144_drop_legacy_git_tables"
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
                BEGIN
                    IF EXISTS (SELECT 1 FROM scope_repositories WHERE vcs_backend <> 'native') THEN
                        RAISE EXCEPTION 'm0144_drop_legacy_git_tables: a repository still uses the legacy Git backend'
                            USING ERRCODE = 'check_violation';
                    END IF;
                END
                $$;
                ALTER TABLE scope_repositories
                    ALTER COLUMN vcs_backend SET DEFAULT 'native',
                    DROP CONSTRAINT scope_repositories_vcs_backend,
                    ADD CONSTRAINT scope_repositories_vcs_backend CHECK (vcs_backend = 'native');
                DROP TABLE IF EXISTS
                    scope_git_compaction_jobs,
                    scope_git_fetch_advertisements,
                    scope_git_heads,
                    scope_git_pool_packs,
                    scope_git_segment_uploads,
                    scope_live_files,
                    scope_file_changes,
                    scope_logical_commits,
                    scope_merge_turn_waiters,
                    scope_merge_turn_leases,
                    scope_repository_history_entries,
                    scope_repository_history_payloads,
                    scope_projection_trees,
                    scope_projection_files,
                    scope_projection_read_models,
                    scope_repository_landing_files,
                    scope_visibility_changes,
                    scope_visibility_change_sets,
                    scope_request_revision_context_receipts,
                    scope_repository_first_push_tokens,
                    scope_repository_git_push_tokens
                    CASCADE;
                "#,
            )
            .await?;
        Ok(())
    }
}
