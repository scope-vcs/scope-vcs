use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0126_cli_session_token_rotation"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_cli_sessions ADD COLUMN token_issued_at_unix bigint;
                UPDATE scope_cli_sessions SET token_issued_at_unix = created_at_unix;
                ALTER TABLE scope_cli_sessions ALTER COLUMN token_issued_at_unix SET NOT NULL;

                CREATE TABLE scope_cli_session_retired_tokens (
                    token_hash character varying NOT NULL,
                    session_id character varying NOT NULL,
                    retired_at_unix bigint NOT NULL,
                    CONSTRAINT scope_cli_session_retired_tokens_pkey PRIMARY KEY (token_hash),
                    CONSTRAINT fk_scope_cli_session_retired_tokens_session
                        FOREIGN KEY (session_id)
                        REFERENCES scope_cli_sessions(id) ON DELETE CASCADE
                );
                CREATE INDEX idx_scope_cli_session_retired_tokens_session
                    ON scope_cli_session_retired_tokens USING btree (session_id);
                "#,
            )
            .await?;
        Ok(())
    }
}
