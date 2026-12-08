use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0141_native_vcs_github_export"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_vcs_main_states (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories (id) ON DELETE CASCADE,
                    main_oid TEXT NOT NULL CHECK (char_length(main_oid) = 40),
                    repo_seq BIGINT NOT NULL CHECK (repo_seq > 0),
                    PRIMARY KEY (repo_id, main_oid)
                );

                CREATE INDEX scope_vcs_main_states_latest_idx
                    ON scope_vcs_main_states (repo_id, repo_seq DESC);

                CREATE TABLE scope_vcs_github_commits (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories (id) ON DELETE CASCADE,
                    incarnation_id TEXT NOT NULL,
                    github_repository_id BIGINT NOT NULL,
                    zone_seqs TEXT NOT NULL,
                    repo_seq BIGINT NOT NULL CHECK (repo_seq >= 0),
                    git_oid TEXT NOT NULL CHECK (char_length(git_oid) = 40),
                    commit_object TEXT NOT NULL,
                    PRIMARY KEY (repo_id, incarnation_id, github_repository_id, zone_seqs)
                );

                CREATE INDEX scope_vcs_github_commits_latest_idx
                    ON scope_vcs_github_commits
                    (repo_id, incarnation_id, github_repository_id, repo_seq DESC);

                ALTER TABLE scope_request_check_evaluations
                    DROP CONSTRAINT scope_request_check_evaluation_check_commit,
                    ADD CONSTRAINT scope_request_check_evaluation_check_commit CHECK (
                        (check_private_main_oid IS NULL) = (check_public_base_oid IS NULL)
                        AND (check_private_main_oid IS NULL OR tested_oid <> head_oid)
                        AND (check_private_main_oid IS NULL OR (
                            length(check_private_main_oid) = 40
                            AND length(check_public_base_oid) = 40
                        ))
                    );
                "#,
            )
            .await?;
        Ok(())
    }
}
