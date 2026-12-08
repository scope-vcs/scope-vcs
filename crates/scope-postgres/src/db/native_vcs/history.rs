use super::rows::{change_id, seq, seq_column, zone, zone_ids};
use crate::{
    db::{NativeVcsStore, json::decode_json},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::{ChangeId, DeltaOp};
use sea_orm::{ConnectionTrait, DatabaseBackend, QueryResult, Statement};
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
    pub author: NativeAuthorFilter<'a>,
    pub limit: usize,
}

pub(super) const CHANGE_COLUMNS: &str =
    "zone_id, zone_seq, repo_seq, change_id, author_id, message, occurred_at_unix, ops_json";

pub(super) fn group(rows: Vec<QueryResult>) -> Result<BTreeMap<u64, NativeChange>, PostgresError> {
    let mut changes = BTreeMap::<u64, NativeChange>::new();
    for row in rows {
        let repo_seq = seq(row.try_get("", "repo_seq")?)?;
        let zone = NativeChangeZone {
            zone: zone(row.try_get("", "zone_id")?)?,
            zone_seq: seq(row.try_get("", "zone_seq")?)?,
            ops: decode_json(row.try_get("", "ops_json")?)?,
        };
        if let Some(change) = changes.get_mut(&repo_seq) {
            change.zones.push(zone);
            continue;
        }
        changes.insert(
            repo_seq,
            NativeChange {
                change_id: change_id(&row.try_get::<String>("", "change_id")?)?,
                repo_seq,
                author_id: row.try_get("", "author_id")?,
                message: row.try_get("", "message")?,
                occurred_at_unix: row.try_get("", "occurred_at_unix")?,
                zones: vec![zone],
            },
        );
    }
    Ok(changes)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_changes"))]
    pub async fn changes(
        &self,
        query: NativeChangeQuery<'_>,
    ) -> Result<Vec<NativeChange>, PostgresError> {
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
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT {CHANGE_COLUMNS} FROM unnest($2::text[]) AS wanted(zone_id)
                     CROSS JOIN LATERAL (
                       SELECT zone_seq, repo_seq, change_id, author_id, message,
                              occurred_at_unix, ops_json
                       FROM scope_vcs_delta_log log
                       WHERE log.repo_id = $1 AND log.zone_id = wanted.zone_id
                         AND ($3::BIGINT IS NULL OR log.repo_seq < $3)
                         AND ($4::BIGINT IS NULL OR log.repo_seq > $4)
                         AND ($5::TEXT IS NULL OR strpos(lower(log.message), lower($5)) > 0)
                         AND ($7::TEXT IS NULL OR log.author_id = $7)
                         AND ($8::TEXT IS NULL OR log.author_id <> $8)
                         AND jsonb_array_length(log.ops_json) > 0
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
                ],
            ))
            .await?;
        let mut changes = group(rows)?.into_values().collect::<Vec<_>>();
        if order == "DESC" {
            changes.reverse();
        }
        changes.truncate(query.limit);
        Ok(changes)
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
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT {CHANGE_COLUMNS} FROM scope_vcs_delta_log
                     WHERE repo_id = $1 AND change_id = $2 AND zone_id = ANY($3::text[])
                     ORDER BY zone_id"
                ),
                vec![
                    repo_id.into(),
                    change.to_hex().into(),
                    zone_ids(zones).into(),
                ],
            ))
            .await?;
        Ok(group(rows)?.into_values().next())
    }
}
