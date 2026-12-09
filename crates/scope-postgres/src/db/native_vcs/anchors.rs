use super::rows::{seq, seq_column, statement};
use crate::{
    db::{NativeVcsStore, integer_columns::u64_to_i64},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait, Value};
use std::collections::{BTreeMap, BTreeSet};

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
            NativeAnchorScope::GitHub(id) => u64_to_i64(id, "GitHub repository id")?.into(),
            NativeAnchorScope::View(view) => view.into(),
        };
        Ok(vec![self.repo_id.into(), self.incarnation_id.into(), key])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NativeAnchorQuery<'a> {
    pub bases: &'a [NativeZoneSeqs],
    pub haves: &'a [String],
    pub window: usize,
    pub cap: usize,
}

impl Default for NativeAnchorQuery<'_> {
    fn default() -> Self {
        Self {
            bases: &[],
            haves: &[],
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeAnchorSeed {
    pub view_id: String,
    pub zones: Vec<ZoneId>,
    pub github_repository_id: Option<u64>,
    pub git_oid: String,
    pub commit_object: String,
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
        zone_seqs: serde_json::from_str(&row.try_get::<String>("", "zone_seqs")?)
            .map_err(PostgresError::internal)?,
        repo_seq: seq(row.try_get("", "repo_seq")?)?,
        git_oid: row.try_get("", "git_oid")?,
        commit_object: row.try_get("", "commit_object")?,
    })
}

fn keys(anchors: &[&NativeGitAnchor]) -> (Vec<String>, Vec<String>) {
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
    let mut seen = BTreeSet::new();
    let mut kept = anchors.iter().collect::<Vec<_>>();
    kept.sort_by_key(|anchor| anchor.repo_seq);
    kept.retain(|anchor| seen.insert(anchor.git_oid.as_str()));
    let repo_seqs = kept
        .iter()
        .map(|anchor| seq_column(anchor.repo_seq))
        .collect::<Result<Vec<_>, _>>()?;
    let objects = kept
        .iter()
        .map(|anchor| anchor.commit_object.clone())
        .collect::<Vec<_>>();
    let (states, oids) = keys(&kept);
    let (table, key) = target.table();
    let filter = target.filter();
    let mut values = target.params()?;
    values.extend([states.into(), repo_seqs.into(), oids.into(), objects.into()]);
    conn.execute_raw(statement(
        &format!(
            "INSERT INTO {table} (
                repo_id, incarnation_id, {key}, zone_seqs, repo_seq, git_oid, commit_object
             )
             SELECT $1, $2, $3, state.zone_seqs, state.repo_seq, state.git_oid, state.object
             FROM UNNEST($4::text[], $5::bigint[], $6::text[], $7::text[])
               AS state(zone_seqs, repo_seq, git_oid, object)
             WHERE NOT EXISTS (SELECT 1 FROM {filter} AND git_oid = state.git_oid)
             ON CONFLICT DO NOTHING"
        ),
        values,
    ))
    .await?;
    let (states, oids) = keys(&anchors.iter().collect::<Vec<_>>());
    let mut values = target.params()?;
    values.extend([states.into(), oids.into()]);
    let row = conn
        .query_one_raw(statement(
            &format!(
                "SELECT EXISTS (
                   SELECT 1 FROM UNNEST($4::text[], $5::text[]) AS ours(zone_seqs, git_oid)
                   JOIN {table} stored ON stored.repo_id = $1 AND stored.incarnation_id = $2
                     AND stored.{key} = $3 AND stored.zone_seqs = ours.zone_seqs
                   WHERE stored.git_oid <> ours.git_oid
                 ) AS diverged"
            ),
            values,
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("anchor divergence check was empty"))?;
    Ok(row.try_get("", "diverged")?)
}

pub(super) async fn forget_view_anchors(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    views: Vec<String>,
) -> Result<(), PostgresError> {
    conn.execute_raw(statement(
        "DELETE FROM scope_vcs_git_anchors WHERE repo_id = $1 AND view_id = ANY($2::text[])",
        vec![repo_id.into(), views.into()],
    ))
    .await?;
    Ok(())
}

pub(super) async fn seed_anchors(
    conn: &impl ConnectionTrait,
    (repo_id, incarnation_id): (&str, &str),
    heads: &NativeZoneSeqs,
    seeds: &[NativeAnchorSeed],
) -> Result<(), PostgresError> {
    let row = conn
        .query_one_raw(statement(
            "SELECT COALESCE(MAX(last_repo_seq), 0) AS repo_seq
             FROM scope_vcs_zone_frontiers WHERE repo_id = $1",
            vec![repo_id.into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("native frontier query was empty"))?;
    let repo_seq = seq(row.try_get("", "repo_seq")?)?;
    for seed in seeds {
        let zone_seqs = seed
            .zones
            .iter()
            .filter_map(|zone| heads.get(zone).map(|seq| (zone.clone(), *seq)))
            .collect::<NativeZoneSeqs>();
        if zone_seqs.is_empty() {
            continue;
        }
        let anchors = [NativeGitAnchor {
            zone_seqs,
            repo_seq,
            git_oid: seed.git_oid.clone(),
            commit_object: seed.commit_object.clone(),
        }];
        let scopes = std::iter::once(NativeAnchorScope::View(&seed.view_id))
            .chain(seed.github_repository_id.map(NativeAnchorScope::GitHub));
        for scope in scopes {
            let target = NativeAnchorTarget {
                repo_id,
                incarnation_id,
                scope,
            };
            insert_anchors(conn, target, &anchors).await?;
        }
    }
    Ok(())
}

impl NativeVcsStore {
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
            .collect::<std::collections::BTreeSet<_>>()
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
        ]);
        let rows = self
            .db
            .query_all_raw(statement(
                &format!(
                    "(SELECT *, true AS chained FROM {filter} AND repo_seq >= COALESCE(LEAST(
                        (SELECT MIN(recent.repo_seq) FROM (
                           SELECT repo_seq FROM {filter} ORDER BY repo_seq DESC LIMIT $5
                         ) AS recent),
                        (SELECT MIN(repo_seq) FROM {filter} AND git_oid = ANY($6::text[]))
                      ), 0)
                      ORDER BY repo_seq DESC LIMIT $7)
                     UNION ALL
                     (SELECT *, false AS chained FROM {filter} AND zone_seqs = ANY($4::text[]))"
                ),
                values,
            ))
            .await?;
        let mut anchors = NativeGitAnchors::default();
        for row in rows {
            let found = anchor(&row)?;
            match row.try_get::<bool>("", "chained")? {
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
        tx.execute_raw(statement(
            &format!("DELETE FROM {}", target.filter()),
            target.params()?,
        ))
        .await?;
        let diverged = insert_anchors(&tx, target, anchors).await?;
        tx.commit().await?;
        Ok(diverged)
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
            .query_all_raw(statement(
                &format!(
                    "SELECT state.main_oid FROM scope_vcs_main_states state
                     WHERE state.repo_id = $1 AND state.main_oid = ANY($4::text[])
                       AND state.repo_seq <= (SELECT MAX(repo_seq) FROM {})",
                    target.filter()
                ),
                values,
            ))
            .await?;
        rows.iter()
            .map(|row| row.try_get("", "main_oid").map_err(PostgresError::from))
            .collect()
    }
}
