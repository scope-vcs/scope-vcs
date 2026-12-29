use super::NativeMainPosition;
use super::rows::NativeRowExt;
use super::rows::seq_column;
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::views::{ViewId, ZoneId};
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait, Value};
use std::collections::{BTreeMap, BTreeSet};

const RETIRED_VIEW_SUFFIX: &str = "/retired";
pub(super) const CURRENT_REPOSITORY: &str = "SELECT id FROM scope_repositories
     WHERE id = $1 AND incarnation_id = $2 FOR KEY SHARE";

pub type NativeZoneSeqs = BTreeMap<ZoneId, u64>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeGitAnchor {
    pub zone_seqs: NativeZoneSeqs,
    pub repo_seq: u64,
    pub git_oid: String,
    pub commit_object: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeAnchorScope<'a> {
    GitHub(u64),
    View(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub struct NativeAnchorTarget<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
    pub scope: NativeAnchorScope<'a>,
}

impl NativeAnchorTarget<'_> {
    fn table(&self) -> (&'static str, &'static str) {
        match self.scope {
            NativeAnchorScope::GitHub(_) => ("scope_vcs_github_commits", "github_repository_id"),
            NativeAnchorScope::View(_) => ("scope_vcs_git_anchors", "view_id"),
        }
    }

    fn filter(&self) -> String {
        let (table, column) = self.table();
        format!("{table} WHERE repo_id = $1 AND incarnation_id = $2 AND {column} = $3")
    }

    fn params(&self) -> Result<Vec<Value>, PostgresError> {
        let key = match self.scope {
            NativeAnchorScope::GitHub(id) => id.to_i64("GitHub repository id")?.into(),
            NativeAnchorScope::View(view) => view.into(),
        };
        Ok(vec![self.repo_id.into(), self.incarnation_id.into(), key])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NativeAnchorQuery<'a> {
    pub bases: &'a [NativeZoneSeqs],
    pub haves: &'a [String],
    pub wants: Option<&'a BTreeSet<String>>,
    pub window: usize,
    pub cap: usize,
}

impl Default for NativeAnchorQuery<'_> {
    fn default() -> Self {
        Self {
            bases: &[],
            haves: &[],
            wants: None,
            window: 1,
            cap: 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeGitAnchors {
    pub chain: Vec<NativeGitAnchor>,
    pub exact: Vec<NativeGitAnchor>,
}

pub fn native_state_key(seqs: &NativeZoneSeqs) -> String {
    let set = seqs
        .iter()
        .filter(|(_, seq)| **seq > 0)
        .collect::<BTreeMap<_, _>>();
    serde_json::to_string(&set).unwrap_or_default()
}

fn anchor(row: &QueryResult) -> Result<NativeGitAnchor, PostgresError> {
    Ok(NativeGitAnchor {
        zone_seqs: serde_json::from_str(&row.col::<String>("zone_seqs")?)
            .map_err(PostgresError::internal)?,
        repo_seq: row.seq("repo_seq")?,
        git_oid: row.col("git_oid")?,
        commit_object: row.col("commit_object")?,
    })
}

fn keys(anchors: &[NativeGitAnchor]) -> (Vec<String>, Vec<String>) {
    anchors
        .iter()
        .map(|anchor| (native_state_key(&anchor.zone_seqs), anchor.git_oid.clone()))
        .unzip()
}

pub(super) async fn insert_anchors(
    conn: &impl ConnectionTrait,
    target: NativeAnchorTarget<'_>,
    anchors: &[NativeGitAnchor],
) -> Result<bool, PostgresError> {
    if anchors.is_empty() {
        return Ok(false);
    }
    let repo_seqs = anchors
        .iter()
        .map(|anchor| seq_column(anchor.repo_seq))
        .collect::<Result<Vec<_>, _>>()?;
    let objects = anchors
        .iter()
        .map(|anchor| anchor.commit_object.clone())
        .collect::<Vec<_>>();
    let (states, oids) = keys(anchors);
    let (table, key) = target.table();
    let filter = target.filter();
    let mut values = target.params()?;
    values.extend([states.into(), repo_seqs.into(), oids.into(), objects.into()]);
    conn.pg_exec(
        &format!(
            "WITH current AS ({CURRENT_REPOSITORY})
             INSERT INTO {table} (
                repo_id, incarnation_id, {key}, zone_seqs, repo_seq, git_oid, commit_object
             )
             SELECT current.id, $2, $3, state.zone_seqs, state.repo_seq, state.git_oid,
                    state.object
             FROM current CROSS JOIN UNNEST($4::text[], $5::bigint[], $6::text[], $7::text[])
               AS state(zone_seqs, repo_seq, git_oid, object)
             WHERE NOT EXISTS (SELECT 1 FROM {filter} AND git_oid = state.git_oid)
             ON CONFLICT DO NOTHING"
        ),
        values,
    )
    .await?;
    let (states, oids) = keys(anchors);
    let mut values = target.params()?;
    values.extend([states.into(), oids.into()]);
    let row = conn
        .pg_one(
            &format!(
                "SELECT EXISTS (
                   SELECT 1 FROM UNNEST($4::text[], $5::text[]) AS ours(zone_seqs, git_oid)
                   JOIN {table} stored ON stored.repo_id = $1 AND stored.incarnation_id = $2
                     AND stored.{key} = $3 AND stored.zone_seqs = ours.zone_seqs
                   WHERE stored.git_oid <> ours.git_oid
                 ) AS diverged"
            ),
            values,
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("anchor divergence check was empty"))?;
    row.col("diverged")
}

pub(super) async fn carry_view_anchor(
    conn: &impl ConnectionTrait,
    view: (&str, &str, &str),
    (from, to): (&NativeMainPosition, &NativeMainPosition),
) -> Result<(), PostgresError> {
    let newest = conn
        .pg_one(
            "SELECT zone_seqs, repo_seq FROM scope_vcs_git_anchors
             WHERE repo_id = $1 AND incarnation_id = $2 AND view_id = $3
             ORDER BY repo_seq DESC LIMIT 1",
            vec![view.0.into(), view.1.into(), view.2.into()],
        )
        .await?;
    let current = match newest {
        Some(row) if row.seq("repo_seq")? == from.repo_seq => Some(row.col::<String>("zone_seqs")?),
        _ => None,
    };
    retire_view_anchors(conn, view, current.as_deref()).await?;
    let Some(current) = current else {
        return Ok(());
    };
    conn.pg_run(
        "UPDATE scope_vcs_git_anchors SET zone_seqs = $5, repo_seq = $6
         WHERE repo_id = $1 AND incarnation_id = $2 AND view_id = $3 AND zone_seqs = $4",
        vec![
            view.0.into(),
            view.1.into(),
            view.2.into(),
            current.into(),
            native_state_key(&to.zone_seqs).into(),
            seq_column(to.repo_seq)?.into(),
        ],
    )
    .await
}

async fn retire_view_anchors(
    conn: &impl ConnectionTrait,
    (repo_id, incarnation_id, view): (&str, &str, &str),
    kept: Option<&str>,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "WITH older AS (
           DELETE FROM scope_vcs_git_anchors
           WHERE repo_id = $1 AND incarnation_id = $2 AND view_id = $3
             AND zone_seqs IS DISTINCT FROM $4::text
           RETURNING repo_seq, git_oid, commit_object
         )
         INSERT INTO scope_vcs_git_anchors
           (repo_id, incarnation_id, view_id, zone_seqs, repo_seq, git_oid, commit_object)
         SELECT $1, $2, $5, git_oid, repo_seq, git_oid, commit_object FROM older
         ON CONFLICT DO NOTHING",
        vec![
            repo_id.into(),
            incarnation_id.into(),
            view.into(),
            kept.into(),
            retired(view).into(),
        ],
    )
    .await
}

fn retired(view: &str) -> String {
    format!("{view}{RETIRED_VIEW_SUFFIX}")
}

pub(super) async fn forget_view_anchors(
    conn: &impl ConnectionTrait,
    (repo_id, incarnation_id): (&str, &str),
    views: Vec<String>,
) -> Result<(), PostgresError> {
    let retired = views.iter().map(|view| retired(view)).collect::<Vec<_>>();
    let views = views.into_iter().chain(retired).collect::<Vec<_>>();
    conn.pg_run(
        "DELETE FROM scope_vcs_git_anchors
         WHERE repo_id = $1 AND incarnation_id = $2 AND view_id = ANY($3::text[])",
        vec![repo_id.into(), incarnation_id.into(), views.into()],
    )
    .await
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_recent_git_views"))]
    pub async fn recent_git_views(
        &self,
        since_unix: u64,
        limit: u64,
    ) -> Result<Vec<(String, String, ViewId, u64)>, PostgresError> {
        self.db
            .pg_all(
                "WITH changed AS (
                     SELECT repo_id, updated_at_unix AS at FROM scope_vcs_zone_frontiers
                     WHERE updated_at_unix >= $1
                     UNION ALL
                     SELECT repo_id, pushed_at_unix FROM scope_requests WHERE pushed_at_unix >= $1
                 ), recent AS (
                     SELECT repo_id, max(at) AS at FROM changed GROUP BY repo_id
                 )
                 SELECT repo.owner_handle, repo.name, anchor.view_id, recent.at
                 FROM recent
                 JOIN scope_repositories repo ON repo.id = recent.repo_id
                 CROSS JOIN LATERAL (
                     SELECT view_id FROM scope_vcs_git_anchors
                     WHERE repo_id = repo.id AND incarnation_id = repo.incarnation_id
                       AND right(view_id, length($3)) <> $3
                     ORDER BY repo_seq DESC LIMIT 1
                 ) anchor
                 ORDER BY recent.at DESC, repo.id LIMIT $2",
                [
                    since_unix.to_i64("recent change time")?.into(),
                    limit.to_i64("recent repository limit")?.into(),
                    RETIRED_VIEW_SUFFIX.into(),
                ],
            )
            .await?
            .iter()
            .map(|row| {
                let view = ViewId::parse(&row.col::<String>("view_id")?)
                    .map_err(PostgresError::internal)?;
                let changed_at = row.u64("at", "recent change time")?;
                Ok((row.col("owner_handle")?, row.col("name")?, view, changed_at))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_git_anchors"))]
    pub async fn git_anchors(
        &self,
        target: NativeAnchorTarget<'_>,
        query: NativeAnchorQuery<'_>,
    ) -> Result<NativeGitAnchors, PostgresError> {
        let limit = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
        let filter = target.filter();
        let mut values = target.params()?;
        let haves_cap = query.cap.max(query.window).max(1);
        let haves = query
            .haves
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(haves_cap)
            .collect::<Vec<_>>();
        values.extend([
            query
                .bases
                .iter()
                .map(native_state_key)
                .collect::<Vec<_>>()
                .into(),
            limit(query.window).into(),
            haves.into(),
            limit(query.cap.max(query.window)).into(),
            query
                .wants
                .into_iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .into(),
        ]);
        let rows = self
            .db
            .pg_all(
                &format!(
                    "(SELECT *, true AS chained FROM {filter} AND repo_seq >= COALESCE(LEAST(
                        (SELECT MIN(recent.repo_seq) FROM (
                           SELECT repo_seq FROM {filter} AND repo_seq <= COALESCE(
                             (SELECT MAX(repo_seq) FROM {filter} AND git_oid = ANY($8::text[])),
                             9223372036854775807
                           ) ORDER BY repo_seq DESC LIMIT $5
                         ) AS recent),
                        (SELECT MIN(repo_seq) FROM {filter} AND git_oid = ANY($6::text[]))
                      ), 0)
                      ORDER BY repo_seq DESC LIMIT $7)
                     UNION ALL
                     (SELECT *, false AS chained FROM {filter} AND zone_seqs = ANY($4::text[]))
                     ORDER BY repo_seq DESC"
                ),
                values,
            )
            .await?;
        let mut anchors = NativeGitAnchors::default();
        for row in rows {
            let found = anchor(&row)?;
            match row.col::<bool>("chained")? {
                true => anchors.chain.push(found),
                false => anchors.exact.push(found),
            }
        }
        Ok(anchors)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_record_git_anchors"))]
    pub async fn record_git_anchors(
        &self,
        target: NativeAnchorTarget<'_>,
        anchors: &[NativeGitAnchor],
        replace: bool,
    ) -> Result<bool, PostgresError> {
        if !replace {
            return insert_anchors(self.db.as_ref(), target, anchors).await;
        }
        let tx = self.db.begin().await?;
        let repository = (target.repo_id, target.incarnation_id);
        let current = vec![repository.0.into(), repository.1.into()];
        if tx.pg_one(CURRENT_REPOSITORY, current).await?.is_none() {
            return Ok(false);
        }
        if let NativeAnchorScope::View(view) = target.scope {
            retire_view_anchors(&tx, (repository.0, repository.1, view), None).await?;
        }
        tx.pg_exec(
            &format!("DELETE FROM {}", target.filter()),
            target.params()?,
        )
        .await?;
        let diverged = insert_anchors(&tx, target, anchors).await?;
        tx.commit().await?;
        Ok(diverged)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_only_knows_retired_main"))]
    pub async fn only_knows_retired_main(
        &self,
        target: NativeAnchorTarget<'_>,
        fetched: &[String],
        held: &[String],
    ) -> Result<bool, PostgresError> {
        let NativeAnchorScope::View(view) = target.scope else {
            return Ok(false);
        };
        let mut values = target.params()?;
        values.extend([
            fetched.to_vec().into(),
            retired(view).into(),
            held.to_vec().into(),
        ]);
        let known = "SELECT 1 FROM scope_vcs_git_anchors
                     WHERE repo_id = $1 AND incarnation_id = $2";
        let row = self
            .db
            .pg_one(
                &format!(
                    "SELECT EXISTS ({known} AND view_id = $5 AND git_oid = ANY($4::text[]))
                        AND NOT EXISTS ({known} AND view_id = $3
                                        AND git_oid = ANY($6::text[])) AS retired_only"
                ),
                values,
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("retired main check was empty"))?;
        row.col("retired_only")
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_main_oids"))]
    pub async fn published_main_oids(
        &self,
        target: NativeAnchorTarget<'_>,
        main_oids: &[String],
    ) -> Result<Vec<String>, PostgresError> {
        let mut values = target.params()?;
        values.push(main_oids.to_vec().into());
        let rows = self
            .db
            .pg_all(
                &format!(
                    "SELECT state.main_oid FROM scope_vcs_main_states state
                     WHERE state.repo_id = $1 AND state.main_oid = ANY($4::text[])
                       AND state.repo_seq <= (SELECT MAX(repo_seq) FROM {})",
                    target.filter()
                ),
                values,
            )
            .await?;
        rows.iter().map(|row| row.col("main_oid")).collect()
    }
}
