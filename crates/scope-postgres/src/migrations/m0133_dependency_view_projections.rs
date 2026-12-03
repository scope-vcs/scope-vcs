use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0133_dependency_view_projections"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_dependency_blob_extractions (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    incarnation_id TEXT NOT NULL,
                    blob_oid TEXT NOT NULL,
                    extractor_version TEXT NOT NULL,
                    extraction JSONB NOT NULL,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, incarnation_id, blob_oid, extractor_version),
                    CONSTRAINT scope_dependency_blob_extractions_values CHECK (
                        length(btrim(incarnation_id)) > 0
                        AND length(btrim(blob_oid)) > 0
                        AND length(btrim(extractor_version)) > 0
                        AND updated_at_unix >= 0
                    )
                );

                CREATE TABLE scope_dependency_view_jobs (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    view_id TEXT NOT NULL,
                    incarnation_id TEXT NOT NULL,
                    repo_version BIGINT NOT NULL,
                    head_oid TEXT NOT NULL,
                    view_manifest_hash TEXT NOT NULL,
                    extractor_versions_key TEXT NOT NULL,
                    status TEXT NOT NULL,
                    last_error TEXT,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, view_id),
                    CONSTRAINT scope_dependency_view_jobs_status CHECK (
                        status IN ('pending', 'ready', 'failed', 'terminal_failure', 'unsupported')
                    ),
                    CONSTRAINT scope_dependency_view_jobs_error CHECK (
                        (status IN ('failed', 'terminal_failure'))
                            = (last_error IS NOT NULL AND length(btrim(last_error)) > 0)
                    ),
                    CONSTRAINT scope_dependency_view_jobs_values CHECK (
                        length(btrim(view_id)) > 0
                        AND length(btrim(incarnation_id)) > 0
                        AND repo_version > 0
                        AND length(btrim(head_oid)) > 0
                        AND length(btrim(view_manifest_hash)) > 0
                        AND length(btrim(extractor_versions_key)) > 0
                        AND updated_at_unix >= 0
                    )
                );
                "#,
            )
            .await?;
        Ok(())
    }
}
