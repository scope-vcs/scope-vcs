use super::{
    reads::NativePathState,
    rows::{path_entry, seq, seq_column, zone},
};
use crate::db::statement;
use crate::{
    db::{NativeVcsStore, begin_metadata_read_snapshot, integer_columns::u64_to_i64},
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use sea_orm::ConnectionTrait;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeHistoryRetention {
    pub keep_seqs: u64,
    pub older_than_unix: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeHistoryPrune {
    pub floor_seq: u64,
    pub path_versions: u64,
    pub deltas: u64,
    pub objects: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeMergeHistory {
    pub history_floor_seq: u64,
    pub current: BTreeMap<ScopePath, NativePathState>,
    pub base: BTreeMap<ScopePath, NativePathState>,
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_merge_history"))]
    pub async fn merge_history(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        paths: &[ScopePath],
        base_seq: u64,
        head_seq: u64,
    ) -> Result<NativeMergeHistory, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let history_floor_seq = tx
            .query_one_raw(statement(
                "SELECT history_floor_seq FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = $2",
                vec![repo_id.into(), zone.as_str().into()],
            ))
            .await?
            .map_or(Ok(0), |row| seq(row.try_get("", "history_floor_seq")?))?;
        let current = path_states(&tx, repo_id, zone, paths, head_seq).await?;
        let moved = paths
            .iter()
            .filter(|path| {
                current
                    .get(*path)
                    .is_some_and(|state| state.last_seq > base_seq)
            })
            .cloned()
            .collect::<Vec<_>>();
        let base = if moved.is_empty() {
            BTreeMap::new()
        } else {
            path_states(&tx, repo_id, zone, &moved, base_seq).await?
        };
        tx.commit().await?;
        Ok(NativeMergeHistory {
            history_floor_seq,
            current,
            base,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_prune_history"))]
    #[cfg(any(test, feature = "test-support"))]
    pub async fn prune_zone_history(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        retention: NativeHistoryRetention,
    ) -> Result<Option<NativeHistoryPrune>, PostgresError> {
        use super::{commit::lock_repository, rebuild::drop_unreferenced_objects};
        use sea_orm::{TransactionTrait, Value};
        use std::collections::BTreeSet;
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id).await?;
        let Some(row) = tx
            .query_one_raw(statement(
                "SELECT head_seq, history_floor_seq FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = $2 FOR UPDATE",
                vec![repo_id.into(), zone.as_str().into()],
            ))
            .await?
        else {
            return Ok(None);
        };
        let head = seq(row.try_get("", "head_seq")?)?;
        let floor = seq(row.try_get("", "history_floor_seq")?)?;
        let Some(target) = head
            .checked_sub(retention.keep_seqs.max(1))
            .filter(|target| *target > floor)
        else {
            return Ok(None);
        };
        let next_floor = seq(tx
            .query_one_raw(statement(
                "SELECT COALESCE(MAX(zone_seq), 0) AS floor FROM scope_vcs_delta_log
                 WHERE repo_id = $1 AND zone_id = $2 AND zone_seq <= $3
                   AND occurred_at_unix < $4",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(target)?.into(),
                    retention.older_than_unix.into(),
                ],
            ))
            .await?
            .ok_or_else(|| PostgresError::internal_message("history floor query was empty"))?
            .try_get("", "floor")?)?;
        if next_floor <= floor {
            return Ok(None);
        }
        let values = || -> Result<Vec<Value>, PostgresError> {
            Ok(vec![
                repo_id.into(),
                zone.as_str().into(),
                seq_column(next_floor)?.into(),
            ])
        };
        let dropped = tx
            .query_all_raw(statement(
                "DELETE FROM scope_vcs_path_versions old
                 WHERE old.repo_id = $1 AND old.zone_id = $2 AND old.zone_seq <= $3
                   AND (
                     (old.is_latest AND old.deleted)
                     OR EXISTS (
                       SELECT 1 FROM scope_vcs_path_versions newer
                       WHERE newer.repo_id = old.repo_id AND newer.zone_id = old.zone_id
                         AND newer.path = old.path AND newer.zone_seq > old.zone_seq
                         AND newer.zone_seq <= $3
                     )
                   )
                 RETURNING old.object_id",
                values()?,
            ))
            .await?;
        let path_versions = dropped.len() as u64;
        let released = tx
            .query_all_raw(statement(
                "DELETE FROM scope_vcs_request_objects requested
                 USING scope_vcs_request_revisions revision, scope_requests request
                 WHERE requested.repo_id = $1 AND requested.zone_id = $2
                   AND revision.revision_id = requested.revision_id
                   AND request.id = revision.request_id
                   AND (request.merged_at_unix IS NOT NULL OR request.closed_at_unix IS NOT NULL)
                 RETURNING requested.object_id",
                vec![repo_id.into(), zone.as_str().into()],
            ))
            .await?;
        let dropped_ids = dropped
            .into_iter()
            .chain(released)
            .filter_map(|row| row.try_get::<Option<String>>("", "object_id").transpose())
            .collect::<Result<BTreeSet<_>, _>>()?;
        let objects = drop_unreferenced_objects(
            &tx,
            (repo_id, zone),
            dropped_ids.into_iter().collect(),
            true,
        )
        .await?;
        let deltas = tx
            .query_one_raw(statement(
                "WITH pruned AS (
                   DELETE FROM scope_vcs_delta_log
                   WHERE repo_id = $1 AND zone_id = $2 AND zone_seq <= $3
                   RETURNING repo_seq
                 ),
                 marked AS (
                   UPDATE scope_vcs_delta_log SET has_other_zones = TRUE
                   WHERE repo_id = $1 AND zone_id <> $2
                     AND repo_seq IN (SELECT repo_seq FROM pruned)
                 )
                 SELECT count(*) AS deltas FROM pruned",
                values()?,
            ))
            .await?
            .ok_or_else(|| PostgresError::internal_message("history prune returned no count"))?
            .try_get::<i64>("", "deltas")?;
        let deltas = u64::try_from(deltas).unwrap_or_default();
        tx.execute_raw(statement(
            "UPDATE scope_vcs_zone_frontiers SET history_floor_seq = $3
             WHERE repo_id = $1 AND zone_id = $2",
            values()?,
        ))
        .await?;
        tx.commit().await?;
        Ok(Some(NativeHistoryPrune {
            floor_seq: next_floor,
            path_versions,
            deltas,
            objects,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_history_candidates"))]
    pub async fn history_archive_candidates(
        &self,
        repos: Vec<String>,
        approvals: serde_json::Value,
        retention: NativeHistoryRetention,
        limit: u64,
    ) -> Result<Vec<(String, ZoneId)>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT frontier.repo_id, frontier.zone_id
                 FROM scope_vcs_zone_frontiers frontier
                 CROSS JOIN LATERAL (
                   SELECT COALESCE(MAX(last_seq), frontier.history_floor_seq) AS base,
                          bool_or(NOT evicted AND last_seq <=
                            (proof.archived_through ->> frontier.zone_id)::bigint) AS pending
                   FROM scope_vcs_history_segments seg
                   LEFT JOIN jsonb_to_recordset($4::jsonb) AS proof(
                     repo_id text, incarnation_id text, archived_through jsonb
                   ) USING (repo_id, incarnation_id)
                   WHERE seg.repo_id = frontier.repo_id AND seg.zone_id = frontier.zone_id
                 ) archive
                 WHERE frontier.repo_id = ANY($5::text[]) AND (archive.pending OR (
                   frontier.head_seq - archive.base > GREATEST($1, 1)
                   AND EXISTS (
                     SELECT 1 FROM scope_vcs_delta_log delta
                     WHERE delta.repo_id = frontier.repo_id
                       AND delta.zone_id = frontier.zone_id
                       AND delta.zone_seq = archive.base + 1
                       AND delta.occurred_at_unix < $2
                   )
                 ))
                 ORDER BY frontier.head_seq - archive.base DESC, frontier.repo_id, frontier.zone_id
                 LIMIT $3",
                vec![
                    u64_to_i64(retention.keep_seqs, "history retention")?.into(),
                    retention.older_than_unix.into(),
                    u64_to_i64(limit, "history archive batch")?.into(),
                    approvals.into(),
                    repos.into(),
                ],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    row.try_get("", "repo_id")?,
                    zone(row.try_get("", "zone_id")?)?,
                ))
            })
            .collect()
    }
}

pub(super) async fn path_states<C: ConnectionTrait>(
    db: &C,
    repo_id: &str,
    zone: &ZoneId,
    paths: &[ScopePath],
    at_seq: u64,
) -> Result<BTreeMap<ScopePath, NativePathState>, PostgresError> {
    let raw = paths
        .iter()
        .map(|path| path.as_str().to_string())
        .collect::<Vec<_>>();
    let mut states = BTreeMap::new();
    for row in db
        .query_all_raw(statement(
            "SELECT probe.path, version.zone_seq, version.mode, version.object_id,
                    version.size_bytes, version.deleted
             FROM unnest($3::text[]) AS probe(path)
             CROSS JOIN LATERAL (
               SELECT zone_seq, mode, object_id, size_bytes, deleted
               FROM scope_vcs_path_versions
               WHERE repo_id = $1 AND zone_id = $2 AND path = probe.path
                 AND zone_seq <= $4
               ORDER BY zone_seq DESC
               LIMIT 1
             ) AS version",
            vec![
                repo_id.into(),
                zone.as_str().into(),
                raw.into(),
                seq_column(at_seq)?.into(),
            ],
        ))
        .await?
    {
        let path = ScopePath::parse(&row.try_get::<String>("", "path")?)
            .map_err(PostgresError::internal)?;
        let entry = path_entry(path.clone(), &row)?;
        let last_seq = seq(row.try_get("", "zone_seq")?)?;
        states.insert(path, NativePathState { last_seq, entry });
    }
    Ok(states)
}
