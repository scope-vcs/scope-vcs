use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0132_dependency_graphs"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_dependency_graphs (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    view_id TEXT NOT NULL,
                    view_manifest_hash TEXT NOT NULL,
                    extractor_versions_key TEXT NOT NULL,
                    incarnation_id TEXT NOT NULL,
                    repo_version BIGINT NOT NULL,
                    head_oid TEXT NOT NULL,
                    codec_version SMALLINT NOT NULL,
                    graph_bytes BYTEA NOT NULL,
                    updated_at_unix BIGINT NOT NULL,
                    PRIMARY KEY (repo_id, view_id, view_manifest_hash, extractor_versions_key),
                    CONSTRAINT scope_dependency_graphs_values CHECK (
                        length(btrim(view_id)) > 0
                        AND length(btrim(view_manifest_hash)) > 0
                        AND length(btrim(extractor_versions_key)) > 0
                        AND length(btrim(incarnation_id)) > 0
                        AND repo_version > 0
                        AND length(btrim(head_oid)) > 0
                        AND codec_version > 0
                        AND updated_at_unix >= 0
                    )
                );

                CREATE INDEX idx_scope_dependency_graphs_repo_view_updated
                    ON scope_dependency_graphs (repo_id, view_id, updated_at_unix DESC);
                "#,
            )
            .await?;
        Ok(())
    }
}
