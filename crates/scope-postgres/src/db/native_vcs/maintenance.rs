use super::rows::NativeRowExt;
use super::{
    commit::{NativeSlabWrite, clear_pending_slabs, fence_repository},
    object_rows::{frame_index_col, frame_offset_col},
    reads::PUBLISHED,
    rows::{NativeSlabRecord, SLAB_COLUMNS},
};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::views::ZoneId;
use scope_vcs::{FRAME_ENTRY_BYTES, ObjectId, SlabObjectLocation};
use sea_orm::{ConnectionTrait, TransactionTrait};
use std::collections::BTreeMap;

const RECLAIM_BATCH: i64 = 256;
const SLAB_KEY_PATTERN: &str = "^vcs/slabs/v1/([0-9a-f]{32}/){3}[0-9a-f]{32}[.]slab$";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativePendingSlab {
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub slab_id: String,
    pub object_key: String,
}

fn slab_identity(slab: &NativeSlabRecord) -> Vec<sea_orm::Value> {
    vec![
        slab.repo_id.as_str().into(),
        slab.incarnation_id.as_str().into(),
        slab.zone.as_str().into(),
        slab.slab_id.as_str().into(),
        slab.object_key.as_str().into(),
    ]
}

async fn ensure_maintenance_row(
    db: &impl ConnectionTrait,
    repo_id: &str,
    incarnation_id: &str,
) -> Result<(), PostgresError> {
    db.pg_run(
        "INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id)
         VALUES ($1, $2) ON CONFLICT DO NOTHING",
        vec![repo_id.into(), incarnation_id.into()],
    )
    .await
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_inline_objects"))]
    pub async fn inline_objects(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        max_objects: u64,
        max_bytes: u64,
    ) -> Result<Vec<(ObjectId, Vec<u8>)>, PostgresError> {
        self.db
            .pg_all(
                &format!(
                    "SELECT object_id, inline_bytes FROM (
                   SELECT object_id, inline_bytes,
                          sum(octet_length(inline_bytes)) OVER (ORDER BY object_id) AS running,
                          row_number() OVER (ORDER BY object_id) AS position
                   FROM (
                     SELECT object.object_id, object.inline_bytes FROM scope_vcs_objects object
                     WHERE object.repo_id = $1 AND object.zone_id = $2
                       AND object.storage_kind = 'inline' AND {PUBLISHED}
                     ORDER BY object.object_id
                     LIMIT $3
                   ) AS candidate
                 ) AS batch
                 WHERE running <= $4 OR position = 1
                 ORDER BY object_id"
                ),
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    max_objects.to_i64("inline object limit")?.into(),
                    max_bytes.to_i64("inline byte limit")?.into(),
                ],
            )
            .await?
            .into_iter()
            .map(|row| Ok((row.oid("object_id")?, row.col("inline_bytes")?)))
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_adopt_inline_objects"))]
    pub async fn move_inline_objects_to_slab(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        slab: &NativeSlabWrite,
        locations: &BTreeMap<ObjectId, SlabObjectLocation>,
    ) -> Result<(), PostgresError> {
        let key_version = i16::try_from(slab.key_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        if !slab.frame_table.len().is_multiple_of(FRAME_ENTRY_BYTES) {
            return Err(PostgresError::invalid_input(
                "slab frame table length is invalid",
            ));
        }
        let mut hex = Vec::with_capacity(locations.len());
        let mut frame_indices = Vec::with_capacity(locations.len());
        let mut frame_offsets = Vec::with_capacity(locations.len());
        for (id, loc) in locations {
            hex.push(id.to_hex());
            frame_indices.push(frame_index_col(loc.frame_index)?);
            frame_offsets.push(frame_offset_col(loc.offset_in_frame)?);
        }
        let tx = self.begin_locked(repo_id, "compact_inline").await?;
        fence_repository(&tx, repo_id, incarnation_id, None).await?;
        tx.pg_exec(
            "INSERT INTO scope_vcs_slabs (
                repo_id, incarnation_id, zone_id, slab_id, object_key, key_version, min_seq,
                max_seq, compressed_bytes, created_at_unix, wrapped_key, frame_table
             )
             SELECT $1, $8, $2, $3, $4, $5,
                    COALESCE(MIN(version.zone_seq), 0), COALESCE(MAX(version.zone_seq), 0),
                    $6, EXTRACT(EPOCH FROM now())::BIGINT, $9, $10
             FROM scope_vcs_path_versions version
             WHERE version.repo_id = $1 AND version.zone_id = $2
               AND version.object_id = ANY($7::text[])",
            vec![
                repo_id.into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                key_version.into(),
                slab.compressed_bytes.to_i64("slab size")?.into(),
                hex.clone().into(),
                incarnation_id.into(),
                slab.wrapped_key.to_vec().into(),
                slab.frame_table.clone().into(),
            ],
        )
        .await?;
        let moved = tx
            .pg_exec(
                "UPDATE scope_vcs_objects AS object
                 SET storage_kind = 'slab', slab_id = $3, inline_bytes = NULL,
                     slab_frame_index = loc.frame_index,
                     slab_frame_offset = loc.offset_in_frame
                 FROM unnest($4::text[], $5::integer[], $6::integer[])
                      AS loc(object_id, frame_index, offset_in_frame)
                 WHERE object.repo_id = $1 AND object.zone_id = $2
                   AND object.storage_kind = 'inline'
                   AND object.object_id = loc.object_id",
                vec![
                    repo_id.into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                    hex.into(),
                    frame_indices.into(),
                    frame_offsets.into(),
                ],
            )
            .await?
            .rows_affected();
        if moved != locations.len() as u64 {
            return Err(PostgresError::conflict(
                "inline objects changed while they were being compacted",
            ));
        }
        clear_pending_slabs(&tx, std::slice::from_ref(&slab.object_key)).await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_list_orphan_slabs"))]
    pub async fn list_orphan_slabs(
        &self,
        repo_id: &str,
        older_than_unix: i64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        self.orphan_slabs(Some(repo_id), older_than_unix, RECLAIM_BATCH)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_list_all_orphan_slabs"))]
    pub async fn list_all_orphan_slabs(
        &self,
        older_than_unix: i64,
        limit: u64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let limit = limit.to_i64("orphan slab limit")?;
        self.orphan_slabs(None, older_than_unix, limit).await
    }

    async fn orphan_slabs(
        &self,
        repo_id: Option<&str>,
        older_than_unix: i64,
        limit: i64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let mut values = vec![older_than_unix.into(), limit.into()];
        let scope = match repo_id {
            Some(repo_id) => {
                values.push(repo_id.into());
                "slab.repo_id = $3"
            }
            None => "TRUE",
        };
        self.db
            .pg_all(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs slab
                     WHERE {scope} AND slab.created_at_unix < $1
                       AND slab.object_key ~ '{SLAB_KEY_PATTERN}'
                       AND right(slab.object_key, 37) = slab.slab_id || '.slab'
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_slab_maintenance q
                         WHERE q.repo_id = slab.repo_id AND q.incarnation_id = slab.incarnation_id
                           AND (q.backup_hold OR q.halted_on = slab.object_key)
                       )
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_objects object
                         WHERE object.repo_id = slab.repo_id AND object.zone_id = slab.zone_id
                           AND object.slab_id = slab.slab_id
                       )
                     ORDER BY slab.created_at_unix, slab.repo_id, slab.zone_id, slab.slab_id
                     LIMIT $2"
                ),
                values,
            )
            .await?
            .iter()
            .map(NativeSlabRecord::from_row)
            .collect()
    }

    pub async fn expired_retired_slabs(
        &self,
        approvals: serde_json::Value,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        self.db
            .pg_all(&format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_retired_slabs slab
                WHERE retired_at < now() - interval '24 hours'
                  AND EXISTS (
                    SELECT FROM jsonb_to_recordset($1::jsonb)
                      AS approved(repo_id text,incarnation_id text,captured_at_unix bigint)
                    WHERE approved.repo_id=slab.repo_id AND approved.incarnation_id=slab.incarnation_id
                      AND retired_at < to_timestamp(approved.captured_at_unix)
                  )
                  AND EXISTS (
                    SELECT 1 FROM scope_vcs_slab_maintenance q
                    WHERE q.repo_id = slab.repo_id AND q.incarnation_id = slab.incarnation_id
                      AND q.delete_retired AND NOT q.backup_hold AND q.halted_on IS DISTINCT FROM slab.object_key
                  )
                ORDER BY retired_at LIMIT 16"
                ), vec![approvals.into()])
            .await?
            .iter()
            .map(NativeSlabRecord::from_row)
            .collect()
    }

    pub async fn claim_slab_deletion(
        &self,
        slab: &NativeSlabRecord,
        retired: bool,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        let (table, permission) = if retired {
            (
                "scope_vcs_retired_slabs",
                "q.delete_retired AND slab.retired_at < now() - interval '24 hours'",
            )
        } else {
            ensure_maintenance_row(&tx, &slab.repo_id, &slab.incarnation_id).await?;
            ("scope_vcs_slabs", "TRUE")
        };
        let claimed = tx
            .pg_one(
                &format!(
                    "SELECT 1 FROM scope_vcs_slab_maintenance q JOIN {table} slab
                 ON slab.repo_id=q.repo_id AND slab.incarnation_id=q.incarnation_id
                 WHERE q.repo_id=$1 AND q.incarnation_id=$2 AND NOT q.backup_hold
                   AND q.halted_on IS DISTINCT FROM $5
                   AND slab.zone_id=$3 AND slab.slab_id=$4 AND slab.object_key=$5 AND {permission}
                   AND NOT EXISTS (
                     SELECT 1 FROM scope_vcs_objects object
                     WHERE object.repo_id=$1 AND object.zone_id=$3 AND object.slab_id=$4
                   ) FOR UPDATE OF q, slab SKIP LOCKED"
                ),
                slab_identity(slab),
            )
            .await?;
        if claimed.is_none() {
            return Ok(false);
        }
        let result = tx.pg_exec(&format!(
                "WITH removed AS (
                   DELETE FROM {table} WHERE repo_id=$1 AND incarnation_id=$2
                     AND zone_id=$3 AND slab_id=$4 AND object_key=$5
                   RETURNING compressed_bytes, repo_id, incarnation_id, zone_id, slab_id, object_key
                 ), queued AS (
                   INSERT INTO scope_vcs_pending_slabs
                     (repo_id, incarnation_id, zone_id, slab_id, object_key, created_at_unix, reclaiming)
                   SELECT repo_id, incarnation_id, zone_id, slab_id, object_key, 0, TRUE FROM removed
                 )
                 UPDATE scope_vcs_slab_maintenance q
                 SET bytes_reclaimed = bytes_reclaimed + removed.compressed_bytes
                 FROM removed WHERE q.repo_id=$1 AND q.incarnation_id=$2"
            ), slab_identity(slab)).await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_record_pending_slab"))]
    pub async fn record_pending_slab(&self, slab: &NativePendingSlab) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "INSERT INTO scope_vcs_pending_slabs (
                    object_key, repo_id, incarnation_id, zone_id, slab_id, created_at_unix
                 ) VALUES ($1, $2, $3, $4, $5, EXTRACT(EPOCH FROM now())::BIGINT)
                 ON CONFLICT (object_key) DO UPDATE SET created_at_unix = EXCLUDED.created_at_unix
                 WHERE NOT scope_vcs_pending_slabs.reclaiming",
                vec![
                    slab.object_key.as_str().into(),
                    slab.repo_id.as_str().into(),
                    slab.incarnation_id.as_str().into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_delete_pending_slab"))]
    pub async fn delete_pending_slab(&self, object_key: &str) -> Result<bool, PostgresError> {
        Ok(self
            .db
            .pg_exec(
                "DELETE FROM scope_vcs_pending_slabs WHERE object_key = $1",
                vec![object_key.into()],
            )
            .await?
            .rows_affected()
            == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_claim_pending_slab"))]
    pub async fn claim_pending_slab_for_reclaim(
        &self,
        slab: &NativePendingSlab,
        cutoff_unix: i64,
    ) -> Result<bool, PostgresError> {
        ensure_maintenance_row(self.db.as_ref(), &slab.repo_id, &slab.incarnation_id).await?;
        let tx = self.begin_locked(&slab.repo_id, "claim_pending").await?;
        let claimed = tx
            .pg_exec(
                "UPDATE scope_vcs_pending_slabs pending SET reclaiming = TRUE
                 WHERE pending.object_key = $1 AND pending.repo_id = $3
                   AND pending.zone_id = $4 AND pending.slab_id = $5
                   AND pending.incarnation_id = $6
                   AND (pending.reclaiming OR (pending.created_at_unix < $2 AND EXISTS (
                     SELECT 1 FROM scope_vcs_slab_maintenance q
                     WHERE q.repo_id = $3 AND q.incarnation_id = $6 AND NOT q.backup_hold
                     FOR SHARE SKIP LOCKED
                   )))
                   AND NOT EXISTS (SELECT 1 FROM scope_vcs_history_segments WHERE object_key = $1)
                   AND NOT EXISTS (
                     SELECT 1 FROM scope_vcs_slabs slab
                     WHERE slab.repo_id = $3 AND slab.zone_id = $4 AND slab.slab_id = $5
                       AND slab.object_key = $1
                   )",
                vec![
                    slab.object_key.as_str().into(),
                    cutoff_unix.into(),
                    slab.repo_id.as_str().into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                    slab.incarnation_id.as_str().into(),
                ],
            )
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(claimed == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_expired_pending_slabs"))]
    pub async fn expired_pending_slabs(
        &self,
        repo_id: Option<&str>,
        older_than_unix: i64,
        limit: u64,
    ) -> Result<Vec<NativePendingSlab>, PostgresError> {
        let mut values = vec![
            older_than_unix.into(),
            limit
                .to_i64("pending slab limit")?
                .min(RECLAIM_BATCH)
                .into(),
        ];
        let scope = match repo_id {
            Some(repo_id) => {
                values.push(repo_id.into());
                "pending.repo_id = $3"
            }
            None => "TRUE",
        };
        self.db
            .pg_all(&format!(
                    "SELECT pending.repo_id, pending.incarnation_id, pending.zone_id,
                            pending.slab_id, pending.object_key
                     FROM scope_vcs_pending_slabs pending
                     WHERE {scope} AND pending.created_at_unix < $1
                       AND (pending.reclaiming OR NOT EXISTS (
                         SELECT 1 FROM scope_vcs_slab_maintenance q
                         WHERE (q.repo_id, q.incarnation_id) = (pending.repo_id, pending.incarnation_id)
                           AND q.backup_hold
                       ))
                       AND pending.object_key ~ '{SLAB_KEY_PATTERN}'
                       AND right(pending.object_key, 37) = pending.slab_id || '.slab'
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_history_segments h WHERE h.object_key = pending.object_key
                       )
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_slabs slab
                         WHERE slab.repo_id = pending.repo_id
                           AND slab.zone_id = pending.zone_id
                           AND slab.slab_id = pending.slab_id
                           AND slab.object_key = pending.object_key
                       )
                     ORDER BY pending.created_at_unix, pending.object_key
                     LIMIT $2"
                ), values)
            .await?
            .into_iter()
            .map(|row| {
                Ok(NativePendingSlab {
                    repo_id: row.col("repo_id")?,
                    incarnation_id: row.col("incarnation_id")?,
                    zone: row.zone("zone_id")?,
                    slab_id: row.col("slab_id")?,
                    object_key: row.col("object_key")?,
                })
            })
            .collect()
    }
}
