use super::{anchors::CURRENT_REPOSITORY, commit::lock_repository};
use crate::{
    db::{NativeVcsStore, sql::PgConnExt, sql::RowExt},
    error::PostgresError,
};
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait, Value};

#[derive(Clone, Copy, Debug)]
pub struct NativeRequestTipScope<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
    pub view_id: &'a str,
    pub policy_digest: &'a str,
}

impl NativeRequestTipScope<'_> {
    fn params(&self) -> Vec<Value> {
        vec![
            self.repo_id.into(),
            self.incarnation_id.into(),
            self.view_id.into(),
            self.policy_digest.into(),
        ]
    }
}

const IN_SCOPE: &str = "tip.repo_id = $1 AND tip.incarnation_id = $2
    AND tip.view_id = $3 AND tip.policy_digest = $4";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeRequestGitTip {
    pub revision_id: String,
    pub git_oid: String,
    pub parent_oid: String,
    pub tree_oid: String,
}

fn request_git_tip(row: &QueryResult) -> Result<NativeRequestGitTip, PostgresError> {
    Ok(NativeRequestGitTip {
        revision_id: row.col("revision_id")?,
        git_oid: row.col("git_oid")?,
        parent_oid: row.col("parent_oid")?,
        tree_oid: row.col("tree_oid")?,
    })
}

pub(super) async fn forget_every_request_tip(
    conn: &impl ConnectionTrait,
    (repo_id, incarnation_id): (&str, &str),
) -> Result<(), PostgresError> {
    conn.pg_run(
        "DELETE FROM scope_vcs_request_git_tips WHERE repo_id = $1 AND incarnation_id = $2",
        vec![repo_id.into(), incarnation_id.into()],
    )
    .await
}

const LONGEST_SAVE_WAIT: &str = "250ms";

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_git_tips"))]
    pub async fn request_git_tips(
        &self,
        scope: NativeRequestTipScope<'_>,
        revision_ids: Vec<String>,
    ) -> Result<Vec<NativeRequestGitTip>, PostgresError> {
        let mut values = scope.params();
        values.push(revision_ids.into());
        self.db
            .pg_all(
                &format!(
                    "SELECT revision_id, git_oid, parent_oid, tree_oid
                     FROM scope_vcs_request_git_tips tip
                     WHERE {IN_SCOPE} AND tip.revision_id = ANY($5::text[])"
                ),
                values,
            )
            .await?
            .iter()
            .map(request_git_tip)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_git_tip_by_oid"))]
    pub async fn request_git_tip_by_oid(
        &self,
        scope: NativeRequestTipScope<'_>,
        git_oid: &str,
    ) -> Result<Option<(String, NativeRequestGitTip)>, PostgresError> {
        let mut values = scope.params();
        values.push(git_oid.into());
        self.db
            .pg_one(
                &format!(
                    "SELECT revision.request_id, tip.revision_id, tip.git_oid, tip.parent_oid,
                            tip.tree_oid
                     FROM scope_vcs_request_git_tips tip
                     JOIN scope_vcs_request_revisions revision
                       ON revision.revision_id = tip.revision_id
                     WHERE {IN_SCOPE} AND tip.git_oid = $5
                     LIMIT 1"
                ),
                values,
            )
            .await?
            .map(|row| Ok((row.col("request_id")?, request_git_tip(&row)?)))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_record_request_git_tips"))]
    pub async fn record_request_git_tips(
        &self,
        scope: NativeRequestTipScope<'_>,
        tips: Vec<NativeRequestGitTip>,
    ) -> Result<(), PostgresError> {
        let column = |value: fn(&NativeRequestGitTip) -> &String| -> Value {
            tips.iter()
                .map(|tip| value(tip).clone())
                .collect::<Vec<_>>()
                .into()
        };
        let mut values = scope.params();
        values.extend([
            column(|tip| &tip.revision_id),
            column(|tip| &tip.git_oid),
            column(|tip| &tip.parent_oid),
            column(|tip| &tip.tree_oid),
        ]);
        let tx = self.db.begin().await?;
        tx.pg_run(
            "SELECT set_config('lock_timeout', $1, true)",
            vec![LONGEST_SAVE_WAIT.into()],
        )
        .await?;
        lock_repository(&tx, scope.repo_id).await?;
        tx.pg_run(
            &format!(
                "WITH current AS ({CURRENT_REPOSITORY})
                 INSERT INTO scope_vcs_request_git_tips (
                    repo_id, incarnation_id, view_id, policy_digest,
                    revision_id, git_oid, parent_oid, tree_oid
                 )
                 SELECT current.id, $2, $3, $4, tip.*
                 FROM current CROSS JOIN
                   UNNEST($5::text[], $6::text[], $7::text[], $8::text[])
                   AS tip(revision_id, git_oid, parent_oid, tree_oid)
                 WHERE NOT EXISTS (
                   SELECT 1 FROM scope_vcs_zone_frontiers
                   WHERE repo_id = $1 AND head_seq > 0 AND policy_digest <> $4
                 )
                 ORDER BY tip.revision_id, tip.git_oid
                 ON CONFLICT DO NOTHING"
            ),
            values,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_forget_request_git_tips"))]
    pub async fn forget_request_git_tips(
        &self,
        scope: NativeRequestTipScope<'_>,
        (revision_ids, git_oids): (Vec<String>, Vec<String>),
    ) -> Result<(), PostgresError> {
        let mut values = scope.params();
        values.extend([revision_ids.into(), git_oids.into()]);
        self.db
            .pg_run(
                &format!(
                    "DELETE FROM scope_vcs_request_git_tips tip
                     WHERE {IN_SCOPE} AND tip.revision_id = ANY($5::text[])
                       AND tip.git_oid = ANY($6::text[])"
                ),
                values,
            )
            .await
    }
}
