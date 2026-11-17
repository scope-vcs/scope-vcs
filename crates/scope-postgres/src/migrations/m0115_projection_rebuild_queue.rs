use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0115_projection_rebuild_queue"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_projection_rebuilds (
                    repo_id TEXT PRIMARY KEY
                        REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    content_version BIGINT NOT NULL,
                    attempts BIGINT NOT NULL DEFAULT 0,
                    next_attempt_at_unix BIGINT NOT NULL,
                    last_error TEXT,
                    traceparent TEXT,
                    CONSTRAINT scope_projection_rebuild_values CHECK (
                        content_version >= 0 AND attempts >= 0 AND next_attempt_at_unix >= 0
                    )
                );
                CREATE INDEX scope_projection_rebuilds_due
                    ON scope_projection_rebuilds (next_attempt_at_unix, repo_id);
                INSERT INTO scope_projection_rebuilds
                    (repo_id, content_version, next_attempt_at_unix, traceparent)
                SELECT DISTINCT ON (repo_id) repo_id, repo_version, next_run_at_unix, traceparent
                FROM scope_outbox_jobs
                WHERE kind = 'projection_read_model_rebuild' AND completed_at_unix IS NULL
                ORDER BY repo_id, repo_version DESC;
                DROP TABLE scope_outbox_jobs;
                "#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "The projection rebuild queue is forward-only".into(),
        ))
    }
}
