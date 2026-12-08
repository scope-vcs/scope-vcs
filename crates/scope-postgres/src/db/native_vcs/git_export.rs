use super::{
    history::{CHANGE_COLUMNS, NativeChange, group},
    reads::NativeZoneHead,
    rows::{seq, statement, zone, zone_ids},
    web_reads::zone_entries_at,
};
use crate::{
    db::{NativeVcsStore, begin_metadata_read_snapshot},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::ZoneEntry;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeExportZone {
    pub head: NativeZoneHead,
    pub base_seq: u64,
    pub base_entries: Vec<ZoneEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeExportSnapshot {
    pub zones: BTreeMap<ZoneId, NativeExportZone>,
    pub changes: Vec<NativeChange>,
}

const RETAINED: &str = "FROM scope_vcs_delta_log log
     JOIN scope_vcs_zone_frontiers frontier
       ON frontier.repo_id = log.repo_id AND frontier.zone_id = log.zone_id
     WHERE log.repo_id = $1 AND log.zone_id = ANY($2::text[])
       AND log.zone_seq > frontier.history_floor_seq AND log.zone_seq <= frontier.head_seq";

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_export_snapshot"))]
    pub async fn export_snapshot(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        max_changes: usize,
    ) -> Result<NativeExportSnapshot, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let limit = i64::try_from(max_changes).unwrap_or(i64::MAX);
        let cutoff = tx
            .query_one_raw(statement(
                &format!(
                    "SELECT MIN(repo_seq) AS cutoff FROM (
                       SELECT DISTINCT log.repo_seq {RETAINED}
                       ORDER BY log.repo_seq DESC LIMIT $3
                     ) AS recent"
                ),
                vec![repo_id.into(), zone_ids(zones).into(), limit.into()],
            ))
            .await?
            .map(|row| row.try_get::<Option<i64>>("", "cutoff"))
            .transpose()?
            .flatten();
        let mut snapshot = NativeExportSnapshot {
            zones: zones
                .iter()
                .map(|zone| (zone.clone(), NativeExportZone::default()))
                .collect(),
            changes: Vec::new(),
        };
        for row in tx
            .query_all_raw(statement(
                "SELECT frontier.zone_id, frontier.head_seq, frontier.history_floor_seq,
                        frontier.policy_digest,
                        COALESCE((
                          SELECT MIN(log.parent_seq) FROM scope_vcs_delta_log log
                          WHERE log.repo_id = frontier.repo_id AND log.zone_id = frontier.zone_id
                            AND log.zone_seq > frontier.history_floor_seq
                            AND log.zone_seq <= frontier.head_seq
                            AND log.repo_seq >= $3
                        ), frontier.head_seq) AS base_seq
                 FROM scope_vcs_zone_frontiers frontier
                 WHERE frontier.repo_id = $1 AND frontier.zone_id = ANY($2::text[])",
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    cutoff.unwrap_or(i64::MAX).into(),
                ],
            ))
            .await?
        {
            let head = NativeZoneHead {
                head_seq: seq(row.try_get("", "head_seq")?)?,
                history_floor_seq: seq(row.try_get("", "history_floor_seq")?)?,
                policy_digest: row.try_get("", "policy_digest")?,
            };
            let base_seq = seq(row.try_get("", "base_seq")?)?;
            snapshot.zones.insert(
                zone(row.try_get("", "zone_id")?)?,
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
        if let Some(cutoff) = cutoff {
            let rows = tx
                .query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        "SELECT {CHANGE_COLUMNS} FROM (
                           SELECT log.zone_id, log.zone_seq, log.repo_seq, log.change_id,
                                  log.author_id, log.message, log.occurred_at_unix, log.ops_json
                           {RETAINED} AND log.repo_seq >= $3
                         ) AS log
                         ORDER BY repo_seq, zone_id"
                    ),
                    vec![repo_id.into(), zone_ids(zones).into(), cutoff.into()],
                ))
                .await?;
            snapshot.changes = group(rows)?.into_values().collect();
        }
        tx.commit().await?;
        Ok(snapshot)
    }
}
