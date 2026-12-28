use super::{
    NativeAnchorScope, NativeAnchorTarget, NativeCommit, NativeGitAnchor, NativeZoneSeqs,
    advance_main,
    anchors::insert_anchors,
    commit::{fence_repository, lock_repository, overlap_query, publish_commit},
    first_push, native_state_key,
    requests::frontiers,
    rows::{NativeRowExt, seq_column},
};
use crate::db::{
    NativeVcsStore,
    github::main_syncs::lock_claimed_github_main_sync,
    locks::{self, RepositoryLock},
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::{repo_config::RepoConfig, views::ZoneId};
use scope_vcs::CommittedZone;
use sea_orm::{DatabaseTransaction, TransactionTrait};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub struct GitHubMainClaim<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
    pub github_repository_id: u64,
    pub claim_token: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeMainPosition {
    pub zone_seqs: NativeZoneSeqs,
    pub repo_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LandedGitHubMain {
    pub position: NativeMainPosition,
    pub committed_zones: BTreeMap<ZoneId, CommittedZone>,
}

#[derive(Clone, Copy)]
pub enum GitHubMainLanding<'a> {
    Anchor {
        git_oid: &'a str,
        commit_object: &'a str,
        full_view: Option<&'a str>,
        history_rewritten: bool,
    },
    MergeParent {
        git_oid: &'a str,
    },
}

impl<'a> GitHubMainClaim<'a> {
    pub fn target(&self, scope: NativeAnchorScope<'a>) -> NativeAnchorTarget<'a> {
        NativeAnchorTarget {
            repo_id: self.repo_id,
            incarnation_id: self.incarnation_id,
            scope,
        }
    }

    async fn record(
        &self,
        tx: &DatabaseTransaction,
        at: &NativeMainPosition,
        landing: GitHubMainLanding<'_>,
    ) -> Result<(), PostgresError> {
        let github = NativeAnchorScope::GitHub(self.github_repository_id);
        match landing {
            GitHubMainLanding::Anchor {
                git_oid,
                commit_object,
                full_view,
                history_rewritten,
            } => {
                let anchor = [NativeGitAnchor {
                    zone_seqs: at.zone_seqs.clone(),
                    repo_seq: at.repo_seq,
                    git_oid: git_oid.to_string(),
                    commit_object: commit_object.to_string(),
                }];
                tx.pg_exec(
                    "DELETE FROM scope_vcs_github_commits
                     WHERE repo_id = $1 AND incarnation_id = $2 AND github_repository_id = $3
                       AND ($6 OR repo_seq >= $4 OR git_oid = $5 OR zone_seqs = $7)",
                    vec![
                        self.repo_id.into(),
                        self.incarnation_id.into(),
                        self.github_repository_id
                            .to_i64("GitHub repository id")?
                            .into(),
                        seq_column(at.repo_seq)?.into(),
                        git_oid.into(),
                        history_rewritten.into(),
                        native_state_key(&at.zone_seqs).into(),
                    ],
                )
                .await?;
                insert_anchors(tx, self.target(github), &anchor).await?;
                if let Some(view) = full_view {
                    let view = self.target(NativeAnchorScope::View(view));
                    insert_anchors(tx, view, &anchor).await?;
                }
            }
            GitHubMainLanding::MergeParent { git_oid } => {
                tx.pg_run(
                    "INSERT INTO scope_github_main_merges
                        (repo_id, github_repository_id, git_oid, repo_seq)
                     VALUES ($1, $2, $3, $4)
                     ON CONFLICT (repo_id, github_repository_id, git_oid) DO UPDATE
                        SET repo_seq = EXCLUDED.repo_seq, request_id = NULL",
                    vec![
                        self.repo_id.into(),
                        self.github_repository_id
                            .to_i64("GitHub repository id")?
                            .into(),
                        git_oid.into(),
                        seq_column(at.repo_seq)?.into(),
                    ],
                )
                .await?;
            }
        }
        Ok(())
    }
}

pub(super) async fn main_position(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<NativeMainPosition, PostgresError> {
    let (_, heads) = frontiers(tx, repo_id, None).await?;
    let row = tx
        .pg_one(
            "SELECT repo_config, COALESCE((SELECT MAX(last_repo_seq)
                FROM scope_vcs_zone_frontiers WHERE repo_id = $1), 0) AS repo_seq
             FROM scope_repositories WHERE id = $1",
            vec![repo_id.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::not_found("repository not found"))?;
    let config: RepoConfig = row.json("repo_config")?;
    Ok(NativeMainPosition {
        zone_seqs: heads
            .into_iter()
            .filter(|(zone, ..)| config.views().has_zone(zone))
            .map(|(zone, head, _)| (zone, head))
            .collect(),
        repo_seq: row.seq("repo_seq")?,
    })
}

async fn require_main_at(
    tx: &DatabaseTransaction,
    repo_id: &str,
    expected: &NativeZoneSeqs,
) -> Result<(), PostgresError> {
    let current = main_position(tx, repo_id).await?;
    if native_state_key(&current.zone_seqs) != native_state_key(expected) {
        return Err(PostgresError::conflict(
            "Scope main moved while GitHub main was being brought in",
        ));
    }
    Ok(())
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_commit_github_main"))]
    pub async fn commit_github_main(
        &self,
        claim: GitHubMainClaim<'_>,
        commit: &NativeCommit,
        expected: &NativeZoneSeqs,
        landing: GitHubMainLanding<'_>,
    ) -> Result<Option<LandedGitHubMain>, PostgresError> {
        let overlap = overlap_query(commit);
        let first_push_path = first_push::only_path(commit);
        let tx = self.db.begin().await?;
        locks::lock_repository(&tx, claim.repo_id, RepositoryLock::MainRead).await?;
        lock_repository(&tx, claim.repo_id).await?;
        if !lock_claimed_github_main_sync(&tx, claim.repo_id, claim.claim_token).await? {
            return Ok(None);
        }
        fence_repository(
            &tx,
            claim.repo_id,
            claim.incarnation_id,
            Some(&commit.repo_config),
        )
        .await?;
        require_main_at(&tx, claim.repo_id, expected).await?;
        first_push::require(&tx, commit, first_push_path).await?;
        let committed = publish_commit(&tx, commit, overlap).await?;
        let landed = main_position(&tx, claim.repo_id).await?;
        claim.record(&tx, &landed, landing).await?;
        tx.commit().await?;
        Ok(Some(LandedGitHubMain {
            position: landed,
            committed_zones: committed,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_link_github_main"))]
    pub async fn link_github_main(
        &self,
        claim: GitHubMainClaim<'_>,
        at: &NativeMainPosition,
        landing: GitHubMainLanding<'_>,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        locks::lock_repository(&tx, claim.repo_id, RepositoryLock::MainRead).await?;
        lock_repository(&tx, claim.repo_id).await?;
        if !lock_claimed_github_main_sync(&tx, claim.repo_id, claim.claim_token).await? {
            return Ok(false);
        }
        fence_repository(&tx, claim.repo_id, claim.incarnation_id, None).await?;
        require_main_at(&tx, claim.repo_id, &at.zone_seqs).await?;
        claim.record(&tx, at, landing).await?;
        advance_main(&tx, claim.repo_id, now_unix).await?;
        tx.commit().await?;
        Ok(true)
    }
}
