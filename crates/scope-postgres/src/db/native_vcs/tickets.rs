use super::rows::NativeRowExt;
use super::{
    NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor,
    anchors::insert_anchors,
    commit::{NativeCommit, fence_repository, overlap_query, publish_commit},
    first_push,
    github_sync::main_position,
    rows::zone_ids,
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{
    db::{NativeVcsStore, sql::encode_json},
    error::PostgresError,
};
use scope_domain::{
    repo_control::ROOT_AGENT_INSTRUCTIONS,
    repository::access::{MainPushMode, RepositoryActor},
    views::{ViewId, ZoneId},
};
use scope_vcs::ApplyResponse;
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use std::collections::BTreeMap;

const RECEIPT_TTL_SECONDS: i64 = 24 * 60 * 60;

pub struct NativePushAttempt<'a> {
    pub ticket_id: &'a str,
    pub view: &'a ViewId,
    pub request_digest: String,
}

pub struct NativePushResult {
    pub response: ApplyResponse,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeGitCommit {
    pub oid: String,
    pub object: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeUploadTicket {
    pub ticket_id: String,
    pub repo_id: String,
    pub view: ViewId,
    pub author_id: String,
    pub incarnation_id: String,
    pub policy_digest: String,
    pub expected_zone_seqs: BTreeMap<ZoneId, u64>,
    pub expires_at_unix: i64,
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_insert_ticket"))]
    pub async fn insert_upload_ticket(
        &self,
        ticket: &NativeUploadTicket,
        now_unix: i64,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_exec(
                "WITH expired AS (
                     DELETE FROM scope_vcs_push_receipts
                     WHERE ticket_id IN (
                         SELECT ticket_id FROM scope_vcs_push_receipts
                         WHERE retry_until_unix < EXTRACT(EPOCH FROM statement_timestamp())::BIGINT
                         ORDER BY retry_until_unix LIMIT 256 FOR UPDATE SKIP LOCKED
                     )
                 )
                 DELETE FROM scope_vcs_upload_tickets WHERE ticket_id IN (
                     SELECT ticket_id FROM scope_vcs_upload_tickets
                     WHERE expires_at_unix < $1 ORDER BY expires_at_unix
                     LIMIT 256 FOR UPDATE SKIP LOCKED
                 )",
                [now_unix.into()],
            )
            .await?;
        self.db
            .pg_run(
                "INSERT INTO scope_vcs_upload_tickets (
                    ticket_id, repo_id, view_id, author_id, incarnation_id, policy_digest,
                    expected_zone_seqs_json, expires_at_unix
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                [
                    ticket.ticket_id.as_str().into(),
                    ticket.repo_id.as_str().into(),
                    ticket.view.as_str().into(),
                    ticket.author_id.as_str().into(),
                    ticket.incarnation_id.as_str().into(),
                    ticket.policy_digest.as_str().into(),
                    encode_json(&ticket.expected_zone_seqs)?.into(),
                    ticket.expires_at_unix.into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_ticket"))]
    pub async fn upload_ticket(
        &self,
        ticket_id: &str,
    ) -> Result<Option<NativeUploadTicket>, PostgresError> {
        let Some(row) = self
            .db
            .pg_one(
                "SELECT ticket_id, repo_id, view_id, author_id, incarnation_id, policy_digest,
                        expected_zone_seqs_json, expires_at_unix
                 FROM scope_vcs_upload_tickets WHERE ticket_id = $1",
                [ticket_id.into()],
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(NativeUploadTicket {
            ticket_id: row.col("ticket_id")?,
            repo_id: row.col("repo_id")?,
            view: ViewId::parse(&row.col::<String>("view_id")?)?,
            author_id: row.col("author_id")?,
            incarnation_id: row.col("incarnation_id")?,
            policy_digest: row.col("policy_digest")?,
            expected_zone_seqs: row.json("expected_zone_seqs_json")?,
            expires_at_unix: row.col("expires_at_unix")?,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_push_receipt"))]
    pub async fn push_receipt(
        &self,
        attempt: &NativePushAttempt<'_>,
        repo_id: &str,
        incarnation_id: &str,
        author_id: &str,
        policy_digest: &str,
    ) -> Result<Option<ApplyResponse>, PostgresError> {
        attempt
            .receipt(
                self.db.as_ref(),
                repo_id,
                incarnation_id,
                author_id,
                policy_digest,
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_commit_push"))]
    pub async fn commit_push(
        &self,
        commit: NativeCommit,
        attempt: Option<NativePushAttempt<'_>>,
        git_commit: Option<&NativeGitCommit>,
    ) -> Result<NativePushResult, PostgresError> {
        let overlap = overlap_query(&commit);
        let owner_path = first_push::only_path(&commit);
        let tx = self.begin_locked(&commit.repo_id, "commit").await?;
        fence_repository(
            &tx,
            &commit.repo_id,
            &commit.incarnation_id,
            Some(&commit.repo_config),
        )
        .await?;
        if let Some(attempt) = &attempt
            && let Some(response) = attempt
                .receipt(
                    &*tx,
                    &commit.repo_id,
                    &commit.incarnation_id,
                    &commit.author_id,
                    &commit.policy_digest,
                )
                .await?
        {
            tx.commit().await?;
            return Ok(NativePushResult {
                response,
                replayed: true,
            });
        }
        if owner_path.is_some()
            || commit
                .zones
                .iter()
                .flat_map(|zone| &zone.ops)
                .any(|op| op.path().as_str() == ROOT_AGENT_INSTRUCTIONS)
        {
            let current = crate::db::git_push_reads::git_push_state_for_id(
                &*tx,
                &commit.repo_id,
                &commit.author_id,
            )
            .await?
            .ok_or_else(|| PostgresError::not_found("repository not found"))?;
            if let Some(path) = owner_path
                && current.access.actor != RepositoryActor::Owner
            {
                return Err(PostgresError::permission_denied(format!(
                    "only the repository owner can change {path}; leave it out and push again"
                )));
            }
            if !matches!(
                current
                    .access
                    .main_push_mode(current.lifecycle_state, current.repo_config.views()),
                MainPushMode::FirstPush | MainPushMode::Ready
            ) {
                return Err(PostgresError::permission_denied(
                    "changing AGENTS.md requires full-view push access",
                ));
            }
        }
        let first_commit = match git_commit {
            Some(git_commit) if main_position(&tx, &commit.repo_id).await?.repo_seq == 0 => {
                Some(git_commit)
            }
            _ => None,
        };
        let committed_zones = publish_commit(&tx, &commit, overlap).await?;
        if let Some(git_commit) = first_commit {
            let position = main_position(&tx, &commit.repo_id).await?;
            let target = NativeAnchorTarget {
                repo_id: &commit.repo_id,
                incarnation_id: &commit.incarnation_id,
                scope: NativeAnchorScope::View(commit.repo_config.views().full().as_str()),
            };
            let anchor = NativeGitAnchor {
                zone_seqs: position.zone_seqs,
                repo_seq: position.repo_seq,
                git_oid: git_commit.oid.clone(),
                commit_object: git_commit.object.clone(),
            };
            insert_anchors(&*tx, target, &[anchor]).await?;
        }
        let mut response = ApplyResponse {
            change_id: commit.change_id,
            frontier: BTreeMap::new(),
            committed_zones,
            merged_paths: commit.zones.iter().map(|zone| zone.ops.len()).sum(),
            policy_digest: commit.policy_digest.clone(),
        };
        if let Some(attempt) = attempt {
            let visible = commit
                .repo_config
                .views()
                .view_zones(attempt.view)
                .into_iter()
                .collect::<Vec<_>>();
            let heads = tx.pg_all(
                "SELECT visible.zone_id, COALESCE(f.head_seq, 0) AS head_seq
                 FROM unnest($2::text[]) visible(zone_id)
                 LEFT JOIN scope_vcs_zone_frontiers f ON f.repo_id = $1 AND f.zone_id = visible.zone_id",
                vec![commit.repo_id.as_str().into(), zone_ids(&visible).into()],
            ).await?;
            for row in heads {
                response
                    .frontier
                    .insert(row.zone("zone_id")?, row.seq("head_seq")?);
            }
            attempt.consume(&tx, &commit, &response).await?;
        }
        tx.commit().await?;
        Ok(NativePushResult {
            response,
            replayed: false,
        })
    }
}

impl NativePushAttempt<'_> {
    async fn receipt(
        &self,
        db: &impl ConnectionTrait,
        repo_id: &str,
        incarnation_id: &str,
        author_id: &str,
        policy_digest: &str,
    ) -> Result<Option<ApplyResponse>, PostgresError> {
        let Some(row) = db
            .pg_one(
                "SELECT request_digest, response_json, policy_digest FROM scope_vcs_push_receipts
             WHERE ticket_id = $1 AND repo_id = $2 AND incarnation_id = $3
               AND author_id = $4 AND view_id = $5
               AND retry_until_unix >= EXTRACT(EPOCH FROM clock_timestamp())::BIGINT",
                vec![
                    self.ticket_id.into(),
                    repo_id.into(),
                    incarnation_id.into(),
                    author_id.into(),
                    self.view.as_str().into(),
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        if row.col::<String>("policy_digest")? != policy_digest {
            return Err(PostgresError::conflict(
                "repository visibility policy changed since the push",
            ));
        }
        if row.col::<String>("request_digest")? != self.request_digest {
            return Err(PostgresError::conflict(
                "upload ticket was used for a different change",
            ));
        }
        row.json("response_json").map(Some)
    }

    async fn consume(
        &self,
        tx: &DatabaseTransaction,
        commit: &NativeCommit,
        response: &ApplyResponse,
    ) -> Result<(), PostgresError> {
        let inserted = tx
            .pg_exec(
                "WITH consumed AS (
                DELETE FROM scope_vcs_upload_tickets
                WHERE ticket_id = $1 AND repo_id = $2 AND incarnation_id = $3
                  AND author_id = $4 AND view_id = $5 AND policy_digest = $6
                  AND expires_at_unix >= EXTRACT(EPOCH FROM clock_timestamp())::BIGINT
                RETURNING ticket_id, repo_id, incarnation_id, author_id, view_id, policy_digest
             )
             INSERT INTO scope_vcs_push_receipts (
                ticket_id, repo_id, incarnation_id, author_id, view_id, policy_digest,
                request_digest, response_json, retry_until_unix
             )
             SELECT ticket_id, repo_id, incarnation_id, author_id, view_id, policy_digest,
                    $7, $8, EXTRACT(EPOCH FROM clock_timestamp())::BIGINT + $9
             FROM consumed",
                vec![
                    self.ticket_id.into(),
                    commit.repo_id.as_str().into(),
                    commit.incarnation_id.as_str().into(),
                    commit.author_id.as_str().into(),
                    self.view.as_str().into(),
                    commit.policy_digest.as_str().into(),
                    self.request_digest.as_str().into(),
                    encode_json(response)?.into(),
                    RECEIPT_TTL_SECONDS.into(),
                ],
            )
            .await?
            .rows_affected();
        if inserted != 1 {
            return Err(PostgresError::conflict(
                "upload ticket expired or was already used",
            ));
        }
        Ok(())
    }
}
