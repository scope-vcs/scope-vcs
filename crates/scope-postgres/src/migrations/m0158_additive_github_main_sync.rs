use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0158_additive_github_main_sync"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_github_main_syncs (
                    repo_id character varying PRIMARY KEY
                        REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    github_repository_id bigint NOT NULL CHECK (github_repository_id > 0),
                    enabled_by_user_id character varying NOT NULL
                        REFERENCES scope_users(id) ON DELETE CASCADE,
                    state character varying NOT NULL
                        CHECK (state IN ('queued', 'running', 'succeeded', 'failed')),
                    attempts integer NOT NULL CHECK (attempts >= 0),
                    last_error text,
                    run_again boolean NOT NULL,
                    next_attempt_at_unix bigint NOT NULL,
                    lease_until_unix bigint,
                    claim_token character varying,
                    queued_at_unix bigint NOT NULL,
                    finished_at_unix bigint,
                    CHECK ((state = 'running') = (lease_until_unix IS NOT NULL)),
                    CHECK ((state = 'running') = (claim_token IS NOT NULL)),
                    CHECK ((state IN ('succeeded', 'failed')) = (finished_at_unix IS NOT NULL)),
                    CHECK (state <> 'failed' OR last_error IS NOT NULL)
                 );
                 CREATE INDEX scope_github_main_syncs_due_idx
                    ON scope_github_main_syncs (next_attempt_at_unix)
                    WHERE state IN ('queued', 'running');
                 CREATE TABLE scope_github_main_merges (
                    repo_id character varying NOT NULL
                        REFERENCES scope_repositories(id) ON DELETE CASCADE,
                    github_repository_id bigint NOT NULL CHECK (github_repository_id > 0),
                    git_oid text NOT NULL CHECK (char_length(git_oid) = 40),
                    repo_seq bigint CHECK (repo_seq > 0),
                    request_id character varying
                        REFERENCES scope_requests(id) ON DELETE CASCADE,
                    PRIMARY KEY (repo_id, github_repository_id, git_oid),
                    CHECK (num_nonnulls(repo_seq, request_id) = 1)
                 );
                 CREATE INDEX scope_github_main_merges_request_idx
                    ON scope_github_main_merges (request_id) WHERE request_id IS NOT NULL",
            )
            .await?;
        Ok(())
    }
}
