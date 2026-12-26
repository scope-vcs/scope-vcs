use super::rows::NativeRowExt;
use super::{
    history::{CHANGE_COLUMNS, NativeChange, OTHER_ZONES, group},
    reads::NativeZoneHead,
    rows::{seq_column, zone_ids},
    web_reads::zone_entries_at,
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{
    db::{NativeVcsStore, begin_metadata_read_snapshot},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::ZoneEntry;
use sea_orm::ConnectionTrait;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeExportZone {
    pub head: NativeZoneHead,
    pub base_seq: u64,
    pub base_entries: Vec<ZoneEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeExportSnapshot {
    pub since_repo_seq: u64,
    pub zones: BTreeMap<ZoneId, NativeExportZone>,
    pub changes: Vec<NativeChange>,
}

#[derive(Clone, Copy, Debug)]
pub struct NativeReplayLimits {
    pub changes: usize,
    pub files_per_zone: usize,
    pub message_bytes: usize,
}

const RETAINED: &str = "FROM scope_vcs_history log
     JOIN scope_vcs_zone_frontiers frontier
       ON frontier.repo_id = log.repo_id AND frontier.zone_id = log.zone_id
     WHERE log.repo_id = $1 AND log.zone_id = ANY($2::text[])
       AND log.zone_seq > frontier.history_floor_seq AND log.zone_seq <= frontier.head_seq";

fn snapshot_repo_seq(head: u64, pruned_through: u64, max_changes: u64) -> u64 {
    let stride = (max_changes / 2).max(1);
    let aligned = if head <= max_changes {
        0
    } else {
        (head - stride) / stride * stride
    };
    aligned.max(pruned_through)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_export_snapshot"))]
    pub async fn export_snapshot(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        max_changes: usize,
    ) -> Result<NativeExportSnapshot, PostgresError> {
        self.export_snapshot_from(repo_id, zones, (None, max_changes))
            .await?
            .ok_or_else(|| PostgresError::internal_message("export window was empty"))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_export_snapshot_since"))]
    pub async fn export_snapshot_since(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        (since_repo_seq, max_changes): (u64, usize),
    ) -> Result<Option<NativeExportSnapshot>, PostgresError> {
        self.export_snapshot_from(repo_id, zones, (Some(since_repo_seq), max_changes))
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_changes_after"))]
    pub async fn changes_after(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        (since_repo_seq, max_changes): (u64, usize),
    ) -> Result<Option<NativeExportSnapshot>, PostgresError> {
        let most_rows = max_changes
            .saturating_add(1)
            .saturating_mul(zones.len().max(1));
        let rows = self
            .db
            .pg_all(
                format!(
                    "SELECT {CHANGE_COLUMNS}, frontier_zone_id, head_seq, history_floor_seq,
                            policy_digest, parent_seq
                     FROM (
                       SELECT log.zone_id, log.zone_seq, log.repo_seq, log.change_id,
                              log.author_id, log.message, log.occurred_at_unix, log.ops_json,
                              log.parent_seq, frontier.zone_id AS frontier_zone_id,
                              frontier.head_seq, frontier.history_floor_seq,
                              frontier.policy_digest, {OTHER_ZONES}
                       FROM scope_vcs_zone_frontiers frontier
                       LEFT JOIN scope_vcs_history log
                         ON log.repo_id = frontier.repo_id AND log.zone_id = frontier.zone_id
                        AND log.zone_seq > frontier.history_floor_seq
                        AND log.zone_seq <= frontier.head_seq AND log.repo_seq > $3
                       WHERE frontier.repo_id = $1 AND frontier.zone_id = ANY($2::text[])
                     ) AS log
                     ORDER BY repo_seq NULLS FIRST, zone_id LIMIT $4"
                ),
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    seq_column(since_repo_seq)?.into(),
                    i64::try_from(most_rows).unwrap_or(i64::MAX).into(),
                ],
            )
            .await?;
        let mut snapshot = NativeExportSnapshot {
            since_repo_seq,
            zones: zones
                .iter()
                .map(|zone| (zone.clone(), NativeExportZone::default()))
                .collect(),
            changes: Vec::new(),
        };
        let mut changed = Vec::new();
        let mut seen = BTreeSet::new();
        for row in rows {
            let zone = row.zone("frontier_zone_id")?;
            let head = NativeZoneHead {
                head_seq: row.seq("head_seq")?,
                history_floor_seq: row.seq("history_floor_seq")?,
                policy_digest: row.col("policy_digest")?,
            };
            let changes = row.col::<Option<String>>("zone_id")?.is_some();
            if seen.insert(zone.clone()) {
                let base_seq = match changes {
                    true => row.seq("parent_seq")?,
                    false => head.head_seq,
                };
                let export = NativeExportZone {
                    head,
                    base_seq,
                    base_entries: Vec::new(),
                };
                snapshot.zones.insert(zone, export);
            }
            if changes {
                changed.push(row);
            }
        }
        snapshot.changes = group(changed)?.into_values().collect();
        Ok((snapshot.changes.len() <= max_changes).then_some(snapshot))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_oldest_replayable_seq"))]
    pub async fn oldest_replayable_seq(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        limits: NativeReplayLimits,
    ) -> Result<u64, PostgresError> {
        let limit = |limit| i64::try_from(limit).unwrap_or(i64::MAX);
        self.db
            .pg_one(
                &format!(
                    "SELECT GREATEST(
                       (SELECT MAX(repo_seq) FROM (
                          SELECT log.repo_seq,
                                 ROW_NUMBER() OVER newest AS changes,
                                 SUM(SUM(octet_length(log.message))) OVER newest AS message_bytes
                          {RETAINED}
                          GROUP BY log.repo_seq
                          WINDOW newest AS (ORDER BY log.repo_seq DESC)
                        ) AS recent WHERE changes > $3 OR message_bytes > $5),
                       (SELECT MAX((
                          SELECT log.repo_seq FROM scope_vcs_delta_log log
                          WHERE log.repo_id = $1 AND log.zone_id = zone.id AND log.zone_seq = (
                            SELECT version.zone_seq FROM scope_vcs_path_versions version
                            WHERE version.repo_id = $1 AND version.zone_id = zone.id
                            ORDER BY version.zone_seq DESC OFFSET $4 LIMIT 1
                          )
                        )) FROM UNNEST($2::text[]) AS zone(id)),
                       0
                     ) AS repo_seq"
                ),
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    limit(limits.changes).into(),
                    limit(limits.files_per_zone).into(),
                    limit(limits.message_bytes).into(),
                ],
            )
            .await?
            .map_or(Ok(0), |row| row.seq("repo_seq"))
    }

    async fn export_snapshot_from(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        (since, max_changes): (Option<u64>, usize),
    ) -> Result<Option<NativeExportSnapshot>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let since = match since {
            Some(since)
                if changes_since(&tx, (repo_id, zones), since, max_changes).await?
                    > max_changes =>
            {
                return Ok(None);
            }
            Some(since) => since,
            None => window_start(&tx, repo_id, zones, max_changes).await?,
        };
        let mut snapshot = NativeExportSnapshot {
            since_repo_seq: since,
            zones: zones
                .iter()
                .map(|zone| (zone.clone(), NativeExportZone::default()))
                .collect(),
            changes: Vec::new(),
        };
        let since = seq_column(since)?;
        for row in tx
            .pg_all(
                "SELECT frontier.zone_id, frontier.head_seq, frontier.history_floor_seq,
                        frontier.policy_digest,
                        COALESCE((
                          SELECT MIN(log.parent_seq) FROM scope_vcs_history log
                          WHERE log.repo_id = frontier.repo_id AND log.zone_id = frontier.zone_id
                            AND log.zone_seq > frontier.history_floor_seq
                            AND log.zone_seq <= frontier.head_seq
                            AND log.repo_seq > $3
                        ), frontier.head_seq) AS base_seq
                 FROM scope_vcs_zone_frontiers frontier
                 WHERE frontier.repo_id = $1 AND frontier.zone_id = ANY($2::text[])",
                vec![repo_id.into(), zone_ids(zones).into(), since.into()],
            )
            .await?
        {
            let head = NativeZoneHead {
                head_seq: row.seq("head_seq")?,
                history_floor_seq: row.seq("history_floor_seq")?,
                policy_digest: row.col("policy_digest")?,
            };
            let base_seq = row.seq("base_seq")?;
            snapshot.zones.insert(
                row.zone("zone_id")?,
                NativeExportZone {
                    head,
                    base_seq,
                    base_entries: Vec::new(),
                },
            );
        }
        for (zone_id, export) in &mut snapshot.zones {
            if export.base_seq > 0 {
                export.base_entries =
                    zone_entries_at(&tx, repo_id, zone_id, export.base_seq).await?;
            }
        }
        let rows = tx
            .pg_all(
                format!(
                    "SELECT {CHANGE_COLUMNS} FROM (
                       SELECT log.zone_id, log.zone_seq, log.repo_seq, log.change_id,
                              log.author_id, log.message, log.occurred_at_unix, log.ops_json,
                              {OTHER_ZONES}
                       {RETAINED} AND log.repo_seq > $3
                     ) AS log
                     ORDER BY repo_seq, zone_id"
                ),
                vec![repo_id.into(), zone_ids(zones).into(), since.into()],
            )
            .await?;
        snapshot.changes = group(rows)?.into_values().collect();
        tx.commit().await?;
        Ok(Some(snapshot))
    }
}

async fn changes_since<C: ConnectionTrait>(
    conn: &C,
    (repo_id, zones): (&str, &[ZoneId]),
    since: u64,
    max_changes: usize,
) -> Result<usize, PostgresError> {
    let limit = i64::try_from(max_changes.saturating_add(1)).unwrap_or(i64::MAX);
    let row = conn
        .pg_one(
            &format!(
                "SELECT COUNT(*) AS changes FROM (
                   SELECT DISTINCT log.repo_seq {RETAINED} AND log.repo_seq > $3 LIMIT $4
                 ) AS recent"
            ),
            vec![
                repo_id.into(),
                zone_ids(zones).into(),
                seq_column(since)?.into(),
                limit.into(),
            ],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("export change count was empty"))?;
    Ok(usize::try_from(row.col::<i64>("changes")?).unwrap_or(usize::MAX))
}

async fn window_start<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    zones: &[ZoneId],
    max_changes: usize,
) -> Result<u64, PostgresError> {
    let bounds = conn
        .pg_one(&format!(
                "SELECT COALESCE(MAX(head), 0) AS head, COALESCE(MAX(pruned_through), 0) AS pruned_through
                 FROM (
                   SELECT MAX(log.repo_seq) AS head,
                          CASE WHEN MAX(frontier.history_floor_seq) > 0
                               THEN MIN(log.repo_seq) - 1 END AS pruned_through
                   {RETAINED}
                   GROUP BY log.zone_id
                 ) AS zones"
            ), vec![repo_id.into(), zone_ids(zones).into()])
        .await?
        .ok_or_else(|| PostgresError::internal_message("export bounds query was empty"))?;
    Ok(snapshot_repo_seq(
        bounds.seq("head")?,
        bounds.seq("pruned_through")?,
        u64::try_from(max_changes).unwrap_or(u64::MAX),
    ))
}
