use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0159_additive_request_git_tips"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE scope_vcs_request_git_tips (
                    revision_id text NOT NULL
                        REFERENCES scope_vcs_request_revisions(revision_id) ON DELETE CASCADE,
                    repo_id text NOT NULL,
                    incarnation_id text NOT NULL,
                    view_id text NOT NULL,
                    policy_digest text NOT NULL,
                    git_oid text NOT NULL CHECK (char_length(git_oid) = 40),
                    parent_oid text NOT NULL CHECK (char_length(parent_oid) = 40),
                    tree_oid text NOT NULL CHECK (char_length(tree_oid) = 40),
                    PRIMARY KEY (revision_id, incarnation_id, view_id, policy_digest, git_oid)
                 );
                 CREATE INDEX scope_vcs_request_git_tips_oid_idx
                    ON scope_vcs_request_git_tips (repo_id, git_oid)",
            )
            .await?;
        Ok(())
    }
}
