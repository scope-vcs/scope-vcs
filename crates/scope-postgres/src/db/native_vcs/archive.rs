use super::{
    commit::{NativeSlabWrite, clear_pending_slabs, fence_repository, lock_repository},
    retention::NativeHistoryRetention,
    rows::{object_id, seq, seq_column, statement, zone},
    web_reads::zone_entries_at,
};
use crate::{
    db::{NativeVcsStore, begin_metadata_read_snapshot},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry, blob_id};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_DELTAS: i64 = 128;
const TARGET_SEGMENT_BYTES: i64 = 16 * 1024 * 1024;
const MAX_SEGMENT_BYTES: usize = 128 * 1024 * 1024;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Change {
    repo_seq: u64,
    has_other_zones: bool,
    #[serde(flatten)]
    delta: scope_vcs::ZoneDelta,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct NativeHistorySegment {
    format: u8,
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub base_seq: u64,
    pub last_seq: u64,
    previous: Option<ObjectId>,
    checkpoint: Vec<ZoneEntry>,
    changes: Vec<Change>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NativeArchiveLocation {
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub first_seq: u64,
    pub last_seq: u64,
    pub digest: ObjectId,
    pub object_key: String,
    pub slab_id: String,
    pub key_version: u32,
    pub evicted: bool,
    pub stored_bytes: u64,
}

impl NativeArchiveLocation {
    pub(super) fn from_row(row: QueryResult) -> Result<Self, PostgresError> {
        Ok(Self {
            repo_id: row.try_get("", "repo_id")?,
            incarnation_id: row.try_get("", "incarnation_id")?,
            zone: zone(row.try_get("", "zone_id")?)?,
            first_seq: seq(row.try_get("", "first_seq")?)?,
            last_seq: seq(row.try_get("", "last_seq")?)?,
            digest: object_id(&row.try_get::<String>("", "digest")?)?,
            object_key: row.try_get("", "object_key")?,
            slab_id: row.try_get("", "slab_id")?,
            key_version: u32::try_from(row.try_get::<i32>("", "key_version")?)
                .map_err(PostgresError::internal)?,
            stored_bytes: seq(row.try_get("", "stored_bytes")?)?,
            evicted: row.try_get("", "evicted")?,
        })
    }
}

impl NativeHistorySegment {
    pub fn encode(&self) -> Result<Vec<u8>, PostgresError> {
        let bytes = serde_json::to_vec(self).map_err(PostgresError::internal)?;
        if bytes.len() > MAX_SEGMENT_BYTES {
            return Err(PostgresError::resource_exhausted(
                "native archive exceeds segment size limit",
            ));
        }
        Ok(bytes)
    }

    pub fn references(&self) -> BTreeMap<ObjectId, u64> {
        let mut ids = self
            .checkpoint
            .iter()
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect::<BTreeMap<_, _>>();
        for change in &self.changes {
            for op in &change.delta.ops {
                if let DeltaOp::Upsert {
                    object_id,
                    size_bytes,
                    ..
                } = op
                {
                    ids.insert(*object_id, *size_bytes);
                }
            }
        }
        ids
    }
}

fn inconsistent() -> PostgresError {
    PostgresError::internal_message("native history segment does not match the retained history")
}

pub(super) async fn segment(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    base: u64,
    last: u64,
) -> Result<NativeHistorySegment, PostgresError> {
    if last <= base || last - base > MAX_DELTAS as u64 {
        return Err(inconsistent());
    }
    let values = vec![
        repo_id.into(),
        zone.as_str().into(),
        seq_column(base)?.into(),
    ];
    let row = tx.query_one_raw(statement(
        "SELECT r.incarnation_id, f.history_floor_seq, s.digest
         FROM scope_repositories r
         JOIN scope_vcs_zone_frontiers f ON f.repo_id = r.id AND f.zone_id = $2
         LEFT JOIN scope_vcs_history_segments s ON s.repo_id = r.id AND s.zone_id = $2 AND s.last_seq = $3
         WHERE r.id = $1", values.clone(),
    )).await?.ok_or_else(inconsistent)?;
    let previous = row
        .try_get::<Option<String>>("", "digest")?
        .as_deref()
        .map(object_id)
        .transpose()?;
    let floor = seq(row.try_get("", "history_floor_seq")?)?;
    if base < floor || (base > floor && previous.is_none()) {
        return Err(inconsistent());
    }
    let checkpoint = if previous.is_none() && base != 0 {
        zone_entries_at(tx, repo_id, zone, base).await?
    } else {
        Vec::new()
    };
    let mut args = values;
    args.push(seq_column(last)?.into());
    let mut changes = Vec::new();
    for row in tx
        .query_all_raw(statement(
            "SELECT jsonb_build_object(
            'zone_seq', zone_seq, 'change_id', change_id, 'parent_seq', parent_seq,
            'repo_seq', repo_seq, 'author_id', author_id, 'message', message,
            'occurred_at_unix', occurred_at_unix, 'has_other_zones', has_other_zones,
            'ops', ops_json) AS change
         FROM scope_vcs_history
         WHERE repo_id = $1 AND zone_id = $2 AND zone_seq > $3 AND zone_seq <= $4
         ORDER BY zone_seq",
            args,
        ))
        .await?
    {
        let change: Change =
            serde_json::from_value(row.try_get("", "change")?).map_err(PostgresError::internal)?;
        let parent = base + changes.len() as u64;
        if change.delta.zone_seq != parent + 1 || change.delta.parent_seq != parent {
            return Err(inconsistent());
        }
        changes.push(change);
    }
    if changes.len() as u64 != last - base {
        return Err(inconsistent());
    }
    Ok(NativeHistorySegment {
        format: 1,
        repo_id: repo_id.into(),
        incarnation_id: row.try_get("", "incarnation_id")?,
        zone: zone.clone(),
        base_seq: base,
        last_seq: last,
        previous,
        checkpoint,
        changes,
    })
}

impl NativeVcsStore {
    pub async fn next_history_segment(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        retention: NativeHistoryRetention,
    ) -> Result<Option<NativeHistorySegment>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let Some(row) = tx.query_one_raw(statement(
            "WITH bounds AS (
                SELECT COALESCE((SELECT MAX(last_seq) FROM scope_vcs_history_segments
                                  WHERE repo_id = $1 AND zone_id = $2), history_floor_seq) AS base,
                       head_seq - GREATEST($3, 1) AS target
                FROM scope_vcs_zone_frontiers WHERE repo_id = $1 AND zone_id = $2
             ), batch AS (
                SELECT base, zone_seq,
                       bool_and(occurred_at_unix < $4) OVER (ORDER BY zone_seq) AS expired,
                       SUM(octet_length(ops_json::text) + octet_length(message) + 512) OVER (ORDER BY zone_seq) AS bytes
                FROM bounds JOIN scope_vcs_delta_log ON repo_id = $1 AND zone_id = $2
                WHERE zone_seq > base AND zone_seq <= LEAST(target, base + $5)
             )
             SELECT base, MAX(zone_seq) AS last FROM batch
             WHERE expired AND (bytes <= $6 OR zone_seq = base + 1) GROUP BY base",
            vec![repo_id.into(), zone.as_str().into(), seq_column(retention.keep_seqs)?.into(),
                 retention.older_than_unix.into(), MAX_DELTAS.into(), TARGET_SEGMENT_BYTES.into()],
        )).await? else {return Ok(None)};
        let base = seq(row.try_get("", "base")?)?;
        let last = seq(row.try_get("", "last")?)?;
        let mut candidate = segment(&tx, repo_id, zone, base, last).await?;
        while candidate.changes.len() > 1
            && serde_json::to_vec(&candidate)
                .map_err(PostgresError::internal)?
                .len()
                > TARGET_SEGMENT_BYTES as usize
        {
            candidate
                .changes
                .truncate(candidate.changes.len().div_ceil(2));
            candidate.last_seq = base + candidate.changes.len() as u64;
        }
        tx.commit().await?;
        Ok(Some(candidate))
    }

    pub async fn publish_history_segment(
        &self,
        candidate: &NativeHistorySegment,
        slab: &NativeSlabWrite,
        digest: ObjectId,
    ) -> Result<(), PostgresError> {
        let repo = candidate.repo_id.as_str();
        let zone = &candidate.zone;
        if &slab.zone != zone || blob_id(&candidate.encode()?) != digest {
            return Err(inconsistent());
        }
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo).await?;
        fence_repository(&tx, repo, &candidate.incarnation_id, None).await?;
        let head = tx
            .query_one_raw(statement(
                "SELECT COALESCE((SELECT MAX(last_seq) FROM scope_vcs_history_segments
                             WHERE repo_id = $1 AND zone_id = $2), history_floor_seq) AS base
             FROM scope_vcs_zone_frontiers WHERE repo_id = $1 AND zone_id = $2",
                vec![repo.into(), zone.as_str().into()],
            ))
            .await?
            .ok_or_else(inconsistent)?;
        if seq(head.try_get("", "base")?)? != candidate.base_seq
            || segment(&tx, repo, zone, candidate.base_seq, candidate.last_seq).await? != *candidate
        {
            return Err(PostgresError::conflict(
                "native history changed before archive publication",
            ));
        }
        clear_pending_slabs(&tx, std::slice::from_ref(&slab.object_key)).await?;
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_history_segments
             (repo_id, zone_id, incarnation_id, first_seq, last_seq, digest, slab_id,
              object_key, key_version, stored_bytes)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
            vec![
                repo.into(),
                zone.as_str().into(),
                candidate.incarnation_id.as_str().into(),
                seq_column(candidate.base_seq + 1)?.into(),
                seq_column(candidate.last_seq)?.into(),
                digest.to_hex().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                i32::try_from(slab.key_version)
                    .map_err(PostgresError::internal)?
                    .into(),
                seq_column(slab.compressed_bytes)?.into(),
            ],
        ))
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn history_segments(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        after: u64,
        unprocessed_only: bool,
    ) -> Result<Vec<NativeArchiveLocation>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT * FROM scope_vcs_history_segments WHERE repo_id = $1 AND zone_id = $2
               AND first_seq > $3 AND (NOT $4 OR NOT evicted)
             ORDER BY first_seq LIMIT 64",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(after)?.into(),
                    unprocessed_only.into(),
                ],
            ))
            .await?
            .into_iter()
            .map(NativeArchiveLocation::from_row)
            .collect()
    }

    pub async fn verify_history_segment(
        &self,
        location: &NativeArchiveLocation,
        bytes: &[u8],
    ) -> Result<NativeHistorySegment, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let current = segment(
            &tx,
            &location.repo_id,
            &location.zone,
            location.first_seq - 1,
            location.last_seq,
        )
        .await?;
        tx.commit().await?;
        if current.incarnation_id != location.incarnation_id
            || blob_id(bytes) != location.digest
            || bytes != current.encode()?
        {
            return Err(inconsistent());
        }
        Ok(current)
    }

    pub async fn evict_history_segment(
        &self,
        location: &NativeArchiveLocation,
        verified: &NativeHistorySegment,
    ) -> Result<(), PostgresError> {
        let repo = location.repo_id.as_str();
        let zone = &location.zone;
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo).await?;
        fence_repository(&tx, repo, &location.incarnation_id, None).await?;
        let first = location.first_seq;
        let last = location.last_seq;
        let values = vec![
            repo.into(),
            zone.as_str().into(),
            seq_column(first)?.into(),
            seq_column(last)?.into(),
        ];
        let mut update = values.clone();
        update.push(location.digest.to_hex().into());
        update.push(location.object_key.as_str().into());
        let claimed = tx
            .execute_raw(statement(
                "UPDATE scope_vcs_history_segments SET evicted = true
             WHERE repo_id = $1 AND zone_id = $2 AND first_seq = $3 AND last_seq = $4
               AND digest = $5 AND object_key = $6 AND NOT evicted",
                update,
            ))
            .await?
            .rows_affected();
        if claimed != 1
            || segment(&tx, repo, zone, first - 1, last).await? != *verified
            || blob_id(&verified.encode()?) != location.digest
        {
            return Err(PostgresError::conflict(
                "native segment changed before eviction",
            ));
        }
        let count = tx.execute_raw(statement(
            "UPDATE scope_vcs_delta_log SET archived_ops_hash = sha256(convert_to(ops_json::text, 'UTF8')), ops_json = '[]'
             WHERE repo_id = $1 AND zone_id = $2 AND zone_seq BETWEEN $3 AND $4
               AND archived_ops_hash IS NULL",values,
        )).await?.rows_affected();
        if count != last - first + 1
            || segment(&tx, repo, zone, first - 1, last).await? != *verified
        {
            return Err(inconsistent());
        }
        tx.commit().await?;
        Ok(())
    }
}
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct NativeHistoryCoverage {
    pub policy_or_legacy_floor: u64,
    pub archived_through: u64,
    pub hot_after: u64,
    pub head: u64,
    pub archive_bytes: u64,
}

impl NativeVcsStore {
    pub async fn history_coverage(
        &self,
        repo_id: &str,
        zone: &ZoneId,
    ) -> Result<NativeHistoryCoverage, PostgresError> {
        coverage(self.db.as_ref(), repo_id, zone).await
    }
}

pub(super) async fn coverage(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    zone: &ZoneId,
) -> Result<NativeHistoryCoverage, PostgresError> {
    let row = conn.query_one_raw(statement(
            "WITH chain AS (
               SELECT first_seq,last_seq,stored_bytes,evicted,
                      lag(last_seq) OVER (ORDER BY first_seq) AS previous
               FROM scope_vcs_history_segments WHERE repo_id = $1 AND zone_id = $2
             )
             SELECT f.head_seq, f.history_floor_seq AS floor,
                    COALESCE(max(last_seq), f.history_floor_seq) AS archive,
                    COALESCE(max(last_seq) FILTER (WHERE evicted), f.history_floor_seq) AS hot,
                    COALESCE(sum(stored_bytes),0)::bigint AS bytes,
                    COALESCE(bool_or(first_seq <> COALESCE(previous,f.history_floor_seq)+1
                                      OR last_seq > f.head_seq),false)
                    OR EXISTS (
                         SELECT FROM scope_vcs_delta_log d
                         WHERE d.repo_id = $1 AND d.zone_id = $2
                           AND d.archived_ops_hash IS NOT NULL AND NOT EXISTS (
                             SELECT FROM chain c WHERE c.evicted AND d.zone_seq BETWEEN c.first_seq AND c.last_seq
                           )
                    ) AS gap
             FROM scope_vcs_zone_frontiers f LEFT JOIN chain ON TRUE
             WHERE f.repo_id = $1 AND f.zone_id = $2
             GROUP BY f.head_seq,f.history_floor_seq",
            vec![repo_id.into(),zone.as_str().into()]
        )).await?.ok_or_else(inconsistent)?;
    if row.try_get::<bool>("", "gap")? {
        return Err(inconsistent());
    }
    Ok(NativeHistoryCoverage {
        policy_or_legacy_floor: seq(row.try_get("", "floor")?)?,
        archived_through: seq(row.try_get("", "archive")?)?,
        hot_after: seq(row.try_get("", "hot")?)?,
        head: seq(row.try_get("", "head_seq")?)?,
        archive_bytes: seq(row.try_get("", "bytes")?)?,
    })
}
