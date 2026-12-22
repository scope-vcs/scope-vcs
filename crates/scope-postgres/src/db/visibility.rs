use super::{
    RepositoryStore,
    locks::{RepositoryLock, lock_repository},
    repository_access::{lock_read_access, lock_read_policy},
    sql::{IntColExt, PgConnExt, RowExt, encode_json},
};
use crate::error::PostgresError;
use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, RepoConfigFiles},
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    views::{Views, ZoneId},
};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct VisibilityChange {
    pub path: ScopePath,
    pub before: ZoneId,
    pub after: ZoneId,
    pub history_only: bool,
}

#[derive(Serialize, Deserialize)]
pub struct VisibilityProposal {
    pub reason: String,
    pub views: Views,
    pub before: RepoConfigFiles,
    pub after: RepoConfigFiles,
    pub changes: Vec<VisibilityChange>,
}

pub struct VisibilityRequest<T = VisibilityProposal> {
    pub id: String,
    pub proposal: T,
    pub author: String,
    pub created_at_unix: u64,
    pub approved: Option<bool>,
    pub decided_by: Option<String>,
    pub decided_at_unix: Option<u64>,
    pub stale: bool,
    pub needs_another_reviewer: bool,
}

pub struct VisibilityDecision<'a> {
    pub repo: &'a RepositoryIncarnation,
    pub reviewer_id: &'a str,
    pub request_id: &'a str,
    pub now: u64,
}

fn require_full(context: &RepositoryAccessContext) -> Result<(), PostgresError> {
    context.ensure_member()?;
    if !context.reads_full_view() {
        return Err(PostgresError::permission_denied("full view required"));
    }
    Ok(())
}

impl RepositoryStore {
    pub async fn visibility_review_required(
        &self,
        context: &RepositoryAccessContext,
    ) -> Result<bool, PostgresError> {
        require_full(context)?;
        self.db
            .pg_one(
                "SELECT require_visibility_review FROM scope_repositories
             WHERE incarnation_id = $1 AND change_version = $2",
                [
                    context.record.incarnation_id.as_str().into(),
                    context
                        .record
                        .change_version
                        .to_i64("change version")?
                        .into(),
                ],
            )
            .await?
            .ok_or_else(stale)?
            .col("require_visibility_review")
    }

    pub async fn set_visibility_review(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        required: bool,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo.repository_id(), RepositoryLock::MainWrite).await?;
        super::native_vcs::lock_commit(&tx, repo.repository_id()).await?;
        lock_read_access(&tx, repo, user_id).await?.ensure_owner()?;
        tx.pg_run(
            "UPDATE scope_repositories
             SET require_visibility_review = $2, change_version = change_version + 1
             WHERE incarnation_id = $1 AND require_visibility_review <> $2",
            [repo.incarnation_id().into(), required.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn visibility_request(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        id: &str,
    ) -> Result<Option<VisibilityRequest>, PostgresError> {
        Ok(self
            .read_visibility(repo, user_id, Some(id), None)
            .await?
            .pop())
    }

    pub async fn visibility_summaries(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        before: Option<&str>,
    ) -> Result<Vec<VisibilityRequest<String>>, PostgresError> {
        self.read_visibility(repo, user_id, None, before).await
    }

    async fn read_visibility<T: serde::de::DeserializeOwned>(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        id: Option<&str>,
        before: Option<&str>,
    ) -> Result<Vec<VisibilityRequest<T>>, PostgresError> {
        let (tx, context) = self
            .begin_read_access_snapshot(repo.repository_id(), Some(user_id))
            .await?
            .ok_or_else(|| PostgresError::not_found("repository not found"))?;
        if context.incarnation() != *repo {
            return Err(PostgresError::not_found("repository not found"));
        }
        require_full(&context)?;
        let rows = tx
            .pg_all(
                "SELECT r.id, r.created_at_unix, r.base_version, r.approved, r.decided_at_unix,
                    a.handle AS author, d.handle AS reviewer,
                    repo.require_visibility_review AND r.author_id IS NOT DISTINCT FROM $4 AS needs_another_reviewer,
                    CASE WHEN $2::text IS NULL THEN r.proposal->'reason' ELSE r.proposal END AS proposal
             FROM scope_visibility_requests r
             JOIN scope_repositories repo ON repo.incarnation_id = r.incarnation_id
             LEFT JOIN scope_users a ON a.id = r.author_id
             LEFT JOIN scope_users d ON d.id = r.reviewer_id
             WHERE r.incarnation_id = $1 AND ($2::text IS NULL OR r.id = $2)
               AND ($3::text IS NULL OR (r.created_at_unix, r.id) < (
                 SELECT created_at_unix, id FROM scope_visibility_requests
                 WHERE incarnation_id = $1 AND id = $3))
             ORDER BY r.created_at_unix DESC, r.id DESC LIMIT 51",
                [repo.incarnation_id().into(), id.into(), before.into(), user_id.into()],
            )
            .await?;
        tx.commit().await?;
        rows.iter()
            .map(|row| {
                let approved: Option<bool> = row.col("approved")?;
                Ok(VisibilityRequest {
                    id: row.col("id")?,
                    author: row
                        .col::<Option<String>>("author")?
                        .unwrap_or_else(|| "deleted account".into()),
                    created_at_unix: row.u64("created_at_unix", "creation time")?,
                    stale: approved.is_none()
                        && row.u64("base_version", "base version")?
                            != context.record.change_version,
                    needs_another_reviewer: row.col("needs_another_reviewer")?,
                    approved,
                    decided_by: row.col("reviewer")?,
                    decided_at_unix: row
                        .col::<Option<i64>>("decided_at_unix")?
                        .map(|v| v.to_u64("decision time"))
                        .transpose()?,
                    proposal: row.json("proposal")?,
                })
            })
            .collect()
    }

    pub async fn propose_visibility(
        &self,
        context: &RepositoryAccessContext,
        user_id: &str,
        id: &str,
        now: u64,
        proposal: &VisibilityProposal,
    ) -> Result<(String, u64), PostgresError> {
        let tx = self.db.begin().await?;
        let repo = context.incarnation();
        let current = lock_read_access(&tx, &repo, user_id).await?;
        require_full(&current)?;
        if current.record.change_version != context.record.change_version {
            return Err(stale());
        }
        super::acquire_aggregate_lock(&tx, "visibility-proposal", repo.incarnation_id()).await?;
        let version = current.record.change_version.to_i64("base version")?;
        let payload = encode_json(proposal)?;
        if let Some(row) = tx
            .pg_one(
                "SELECT id, created_at_unix FROM scope_visibility_requests
             WHERE incarnation_id = $1 AND author_id = $2 AND base_version = $3
               AND approved IS NULL AND proposal = $4",
                [
                    repo.incarnation_id().into(),
                    user_id.into(),
                    version.into(),
                    payload.clone().into(),
                ],
            )
            .await?
        {
            tx.commit().await?;
            return Ok((row.col("id")?, row.u64("created_at_unix", "creation time")?));
        }
        tx.pg_run(
            "INSERT INTO scope_visibility_requests
             (id, incarnation_id, author_id, created_at_unix, base_version, proposal)
             VALUES ($1,$2,$3,$4,$5,$6)",
            [
                id.into(),
                repo.incarnation_id().into(),
                user_id.into(),
                now.to_i64("creation time")?.into(),
                version.into(),
                payload.into(),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok((id.to_owned(), now))
    }

    pub async fn decline_visibility(
        &self,
        decision: &VisibilityDecision<'_>,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, decision.repo.repository_id(), RepositoryLock::MainRead).await?;
        decision.record(&tx, None).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn stale() -> PostgresError {
    PostgresError::conflict("Repository changed. Review a new visibility request before approving.")
}

impl VisibilityDecision<'_> {
    pub(super) async fn record(
        &self,
        tx: &DatabaseTransaction,
        candidate: Option<&RepoConfig>,
    ) -> Result<(), PostgresError> {
        let read = lock_read_policy(tx, self.repo, self.reviewer_id).await?;
        let context = read.context;
        require_full(&context)?;
        if !context.access.can_change_file_visibility {
            return Err(PostgresError::permission_denied(
                "permission to change file visibility required",
            ));
        }
        let row = tx.pg_one(
            "UPDATE scope_visibility_requests SET approved = $3, reviewer_id = $4, decided_at_unix = $5
             WHERE id = $1 AND incarnation_id = $2 AND approved IS NULL
             RETURNING base_version, proposal, author_id,
               (SELECT require_visibility_review FROM scope_repositories WHERE incarnation_id = $2) AS independent",
            [self.request_id.into(),self.repo.incarnation_id().into(),candidate.is_some().into(),
             self.reviewer_id.into(),self.now.to_i64("decision time")?.into()],
        ).await?.ok_or_else(|| PostgresError::conflict("visibility request is no longer open"))?;
        if let Some(config) = candidate {
            if row.col::<bool>("independent")?
                && row.col::<Option<String>>("author_id")?.as_deref() == Some(self.reviewer_id)
            {
                return Err(PostgresError::permission_denied(
                    "This repository requires approval from another authorized user.",
                ));
            }
            let proposal: VisibilityProposal = row.json("proposal")?;
            if context.record.change_version != row.u64("base_version", "base version")?
                || proposal.after != config.files
            {
                return Err(stale());
            }
            let mut previous = config.clone();
            previous.files = proposal.before;
            if previous != read.repo_config {
                return Err(stale());
            }
            tx.pg_run(
                "UPDATE scope_repositories SET repo_config = jsonb_set(repo_config, '{files}', $1)
                 WHERE incarnation_id = $2",
                [
                    encode_json(&config.files)?.into(),
                    self.repo.incarnation_id().into(),
                ],
            )
            .await?;
        }
        Ok(())
    }
}
