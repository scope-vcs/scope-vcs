use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0142_native_vcs_git_anchors"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_vcs_git_anchors (
                    repo_id TEXT NOT NULL REFERENCES scope_repositories (id) ON DELETE CASCADE,
                    incarnation_id TEXT NOT NULL,
                    view_id TEXT NOT NULL,
                    zone_seqs TEXT NOT NULL,
                    repo_seq BIGINT NOT NULL CHECK (repo_seq >= 0),
                    git_oid TEXT NOT NULL CHECK (char_length(git_oid) = 40),
                    commit_object TEXT NOT NULL,
                    PRIMARY KEY (repo_id, incarnation_id, view_id, zone_seqs)
                );

                CREATE INDEX scope_vcs_git_anchors_latest_idx
                    ON scope_vcs_git_anchors (repo_id, incarnation_id, view_id, repo_seq DESC);

                CREATE INDEX scope_vcs_git_anchors_oid_idx
                    ON scope_vcs_git_anchors (repo_id, incarnation_id, view_id, git_oid);

                ALTER TABLE scope_vcs_delta_log
                    ADD COLUMN has_other_zones BOOLEAN NOT NULL DEFAULT FALSE;

                UPDATE scope_vcs_delta_log log SET has_other_zones = TRUE
                WHERE EXISTS (
                    SELECT 1 FROM scope_vcs_delta_log other
                    WHERE other.repo_id = log.repo_id AND other.repo_seq = log.repo_seq
                      AND other.change_id = log.change_id
                      AND jsonb_array_length(other.ops_json) = 0
                ) OR EXISTS (
                    SELECT 1 FROM scope_vcs_zone_frontiers frontier
                    WHERE frontier.repo_id = log.repo_id AND frontier.history_floor_seq > 0
                );
                "#,
            )
            .await?;
        Ok(())
    }
}
