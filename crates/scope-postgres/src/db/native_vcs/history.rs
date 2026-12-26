use super::rows::NativeRowExt;
use super::rows::{change_id, seq_column, zone_ids};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::{policy::ScopePath, repo_control::REPO_CONTROL_ROOT, views::ZoneId};
use scope_vcs::{ChangeId, DeltaOp};
use sea_orm::QueryResult;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeChangeZone {
    pub zone: ZoneId,
    pub zone_seq: u64,
    pub ops: Vec<DeltaOp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeChange {
    pub change_id: ChangeId,
    pub repo_seq: u64,
    pub author_id: String,
    pub message: String,
    pub occurred_at_unix: i64,
    pub zones: Vec<NativeChangeZone>,
    pub other_zones: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeChangeSummary {
    pub change_id: ChangeId,
    pub repo_seq: u64,
    pub author_id: String,
    pub message: String,
    pub occurred_at_unix: i64,
    pub file_count: u64,
    pub control_paths: Vec<(ZoneId, ScopePath)>,
    pub other_zones: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeChangeWindow {
    Before(Option<u64>),
    After(u64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeAuthorFilter<'a> {
    #[default]
    All,
    Only(&'a str),
    Exclude(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub struct NativeChangeQuery<'a> {
    pub repo_id: &'a str,
    pub zones: &'a [ZoneId],
    pub window: NativeChangeWindow,
    pub search: Option<&'a str>,
    pub redacted_message: Option<&'a str>,
    pub author: NativeAuthorFilter<'a>,
    pub limit: usize,
}

pub(super) const CHANGE_COLUMNS: &str = "zone_id, zone_seq, repo_seq, change_id, author_id, \
     message, occurred_at_unix, ops_json, other_zones";

pub(super) const OTHER_ZONES: &str = "(log.has_other_zones OR EXISTS (
       SELECT 1 FROM scope_vcs_history other
       WHERE other.repo_id = log.repo_id AND other.change_id = log.change_id
         AND other.repo_seq = log.repo_seq AND other.zone_id <> ALL($2::text[])
         AND jsonb_array_length(other.ops_json) > 0
     )) AS other_zones";

pub(super) fn group(rows: Vec<QueryResult>) -> Result<BTreeMap<u64, NativeChange>, PostgresError> {
    let mut changes = BTreeMap::<u64, NativeChange>::new();
    for row in rows {
        let repo_seq = row.seq("repo_seq")?;
        let zone = NativeChangeZone {
            zone: row.zone("zone_id")?,
            zone_seq: row.seq("zone_seq")?,
            ops: row.json("ops_json")?,
        };
        if let Some(change) = changes.get_mut(&repo_seq) {
            change.zones.push(zone);
            continue;
        }
        changes.insert(
            repo_seq,
            NativeChange {
                change_id: change_id(&row.col::<String>("change_id")?)?,
                repo_seq,
                author_id: row.col("author_id")?,
                message: row.col("message")?,
                occurred_at_unix: row.col("occurred_at_unix")?,
                zones: vec![zone],
                other_zones: row.col("other_zones")?,
            },
        );
    }
    Ok(changes)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_full_view_summaries"))]
    pub async fn full_view_summaries(
        &self,
        query: NativeChangeQuery<'_>,
    ) -> Result<Vec<NativeChangeSummary>, PostgresError> {
        let details = "file_count, '[]'::JSONB AS control_paths, FALSE AS other_zones";
        self.summaries(query, details).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_restricted_view_summaries"))]
    pub async fn restricted_view_summaries(
        &self,
        query: NativeChangeQuery<'_>,
    ) -> Result<Vec<NativeChangeSummary>, PostgresError> {
        let details = format!(
            r#"file_count, jsonb_path_query_array(
                 log.ops_json, '$[*].path ? (@ starts with "{REPO_CONTROL_ROOT}")'
               ) AS control_paths, {OTHER_ZONES}"#
        );
        self.summaries(query, &details).await
    }

    async fn summaries(
        &self,
        query: NativeChangeQuery<'_>,
        details: &str,
    ) -> Result<Vec<NativeChangeSummary>, PostgresError> {
        let rows = self.change_rows(&query, details).await?;
        let mut summaries = Vec::<NativeChangeSummary>::new();
        for row in rows {
            let repo_seq = row.seq("repo_seq")?;
            if summaries
                .last()
                .is_none_or(|last| last.repo_seq != repo_seq)
            {
                summaries.push(NativeChangeSummary {
                    change_id: change_id(&row.col::<String>("change_id")?)?,
                    repo_seq,
                    author_id: row.col("author_id")?,
                    message: row.col("message")?,
                    occurred_at_unix: row.col("occurred_at_unix")?,
                    file_count: 0,
                    control_paths: Vec::new(),
                    other_zones: row.col("other_zones")?,
                });
            }
            if let Some(summary) = summaries.last_mut() {
                let zone = row.zone("zone_id")?;
                let paths = row.json::<Vec<ScopePath>>("control_paths")?.into_iter();
                summary.file_count += row.seq("file_count")?;
                summary
                    .control_paths
                    .extend(paths.map(|path| (zone.clone(), path)));
            }
        }
        summaries.truncate(query.limit);
        Ok(summaries)
    }

    async fn change_rows(
        &self,
        query: &NativeChangeQuery<'_>,
        details: &str,
    ) -> Result<Vec<QueryResult>, PostgresError> {
        if query.zones.is_empty() || query.limit == 0 {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(query.limit).unwrap_or(i64::MAX);
        let (before, after, order) = match query.window {
            NativeChangeWindow::Before(before) => (before, None, "DESC"),
            NativeChangeWindow::After(after) => (None, Some(after), "ASC"),
        };
        let (only_author, excluded_author) = match query.author {
            NativeAuthorFilter::All => (None, None),
            NativeAuthorFilter::Only(author) => (Some(author), None),
            NativeAuthorFilter::Exclude(author) => (None, Some(author)),
        };
        self.db
            .pg_all(
                format!(
                    "SELECT zone_id, log.* FROM unnest($2::text[]) AS wanted(zone_id)
                     CROSS JOIN LATERAL (
                       SELECT zone_seq, repo_seq, change_id, author_id, message,
                              occurred_at_unix, {details}
                       FROM scope_vcs_history log
                       CROSS JOIN LATERAL (
                         SELECT jsonb_array_length(log.ops_json)::BIGINT AS file_count OFFSET 0
                       ) AS counted
                       WHERE log.repo_id = $1 AND log.zone_id = wanted.zone_id
                         AND ($3::BIGINT IS NULL OR log.repo_seq < $3)
                         AND ($4::BIGINT IS NULL OR log.repo_seq > $4)
                         AND ($5::TEXT IS NULL OR strpos(lower(log.message), lower($5)) > 0
                              OR strpos(lower($9::TEXT), lower($5)) > 0)
                         AND ($7::TEXT IS NULL OR log.author_id = $7)
                         AND ($8::TEXT IS NULL OR log.author_id <> $8)
                         AND file_count > 0
                       ORDER BY log.zone_seq {order}
                       LIMIT $6
                     ) AS log
                     ORDER BY repo_seq {order}, zone_id"
                ),
                vec![
                    query.repo_id.into(),
                    zone_ids(query.zones).into(),
                    before.map(seq_column).transpose()?.into(),
                    after.map(seq_column).transpose()?.into(),
                    query.search.map(str::to_string).into(),
                    limit.into(),
                    only_author.map(str::to_string).into(),
                    excluded_author.map(str::to_string).into(),
                    query.redacted_message.map(str::to_string).into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_change"))]
    pub async fn change(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        change: &ChangeId,
    ) -> Result<Option<NativeChange>, PostgresError> {
        if zones.is_empty() {
            return Ok(None);
        }
        let rows = self
            .db
            .pg_all(
                format!(
                    "SELECT {CHANGE_COLUMNS} FROM (
                       SELECT log.*, {OTHER_ZONES} FROM scope_vcs_history log
                       WHERE log.repo_id = $1 AND log.zone_id = ANY($2::text[])
                         AND log.change_id = $3
                     ) AS log
                     ORDER BY zone_id"
                ),
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    change.to_hex().into(),
                ],
            )
            .await?;
        Ok(group(rows)?.into_values().next())
    }
}
