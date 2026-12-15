use super::{
    object_rows::{frame_index_col, frame_offset_col},
    rows::{NativeRowExt, NativeSlabRecord, SLAB_COLUMNS},
};
use crate::{
    db::{
        NativeVcsStore,
        sql::{IntColExt, PgConnExt, RowExt},
    },
    error::PostgresError,
};
use scope_vcs::{FRAME_ENTRY_BYTES, ObjectId, SlabObjectLocation, WRAPPED_SLAB_KEY_BYTES};
use sea_orm::TransactionTrait;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBackfillSlab {
    pub record: NativeSlabRecord,
    pub key_version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSlabBackfillBatch {
    pub incarnation_id: String,
    pub slabs: Vec<NativeBackfillSlab>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeSlabBackfillCounts {
    pub slab_updated: bool,
    pub objects_updated: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NativeSlabLocationCoverage {
    pub total_slabs: u64,
    pub populated_slabs: u64,
    pub remaining_slabs: u64,
    pub total_slab_objects: u64,
    pub populated_slab_objects: u64,
    pub remaining_objects: u64,
    pub wrapped_key_bytes: u64,
    pub frame_table_bytes: u64,
}

impl NativeVcsStore {
    pub async fn slabs_missing_locations(
        &self,
        repo_id: &str,
        limit: u64,
    ) -> Result<NativeSlabBackfillBatch, PostgresError> {
        let limit = limit.to_i64("slab backfill limit")?;
        let repo = self
            .db
            .pg_one(
                "SELECT incarnation_id FROM scope_repositories WHERE id = $1",
                vec![repo_id.into()],
            )
            .await?
            .ok_or_else(|| PostgresError::not_found("repository not found"))?;
        let incarnation_id: String = repo.col("incarnation_id")?;
        let rows = self
            .db
            .pg_all(
                &format!(
                    "SELECT {SLAB_COLUMNS}, key_version
                     FROM scope_vcs_slabs s
                     WHERE s.repo_id = $1 AND s.incarnation_id = $2
                       AND (
                         s.wrapped_key IS NULL
                         OR s.frame_table IS NULL
                         OR EXISTS (
                           SELECT 1 FROM scope_vcs_objects o
                           WHERE o.repo_id = s.repo_id
                             AND o.zone_id = s.zone_id
                             AND o.slab_id = s.slab_id
                             AND o.storage_kind = 'slab'
                             AND (o.slab_frame_index IS NULL OR o.slab_frame_offset IS NULL)
                         )
                       )
                     ORDER BY s.zone_id, s.slab_id
                     LIMIT $3"
                ),
                vec![repo_id.into(), incarnation_id.as_str().into(), limit.into()],
            )
            .await?;
        let mut slabs = Vec::with_capacity(rows.len());
        for row in &rows {
            let version = u32::try_from(row.col::<i16>("key_version")?)
                .map_err(|_| PostgresError::internal_message("slab key version is invalid"))?;
            slabs.push(NativeBackfillSlab {
                record: NativeSlabRecord::from_row(row)?,
                key_version: version,
            });
        }
        Ok(NativeSlabBackfillBatch {
            incarnation_id,
            slabs,
        })
    }

    pub async fn populate_slab_locations(
        &self,
        slab: &NativeBackfillSlab,
        wrapped_key: &[u8; WRAPPED_SLAB_KEY_BYTES],
        frame_table: &[u8],
        locations: &[(ObjectId, SlabObjectLocation)],
    ) -> Result<NativeSlabBackfillCounts, PostgresError> {
        if !frame_table.len().is_multiple_of(FRAME_ENTRY_BYTES) {
            return Err(PostgresError::invalid_input(
                "slab frame table length is invalid",
            ));
        }
        let record = &slab.record;
        let by_id: BTreeMap<ObjectId, SlabObjectLocation> = locations.iter().copied().collect();
        let tx = self.db.begin().await?;
        let Some(current) = tx
            .pg_one(
                "SELECT incarnation_id, object_key, key_version, compressed_bytes
                 FROM scope_vcs_slabs
                 WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3
                 FOR UPDATE",
                vec![
                    record.repo_id.as_str().into(),
                    record.zone.as_str().into(),
                    record.slab_id.as_str().into(),
                ],
            )
            .await?
        else {
            tx.commit().await?;
            return Ok(NativeSlabBackfillCounts::default());
        };
        if current.col::<String>("incarnation_id")? != record.incarnation_id
            || current.col::<String>("object_key")? != record.object_key
            || current.col::<i16>("key_version")? as u32 != slab.key_version
            || current.u64("compressed_bytes", "slab size")? != record.compressed_bytes
        {
            return Err(PostgresError::conflict(
                "slab metadata changed while populating location index",
            ));
        }
        let member_rows = tx
            .pg_all(
                "SELECT object_id, size_bytes
                 FROM scope_vcs_objects
                 WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3
                   AND storage_kind = 'slab'",
                vec![
                    record.repo_id.as_str().into(),
                    record.zone.as_str().into(),
                    record.slab_id.as_str().into(),
                ],
            )
            .await?;
        let mut object_ids = Vec::with_capacity(member_rows.len());
        let mut frame_indices = Vec::with_capacity(member_rows.len());
        let mut frame_offsets = Vec::with_capacity(member_rows.len());
        let mut sizes = Vec::with_capacity(member_rows.len());
        for row in &member_rows {
            let id = row.oid("object_id")?;
            let size = row.u64("size_bytes", "object size")?;
            let Some(loc) = by_id.get(&id) else {
                return Err(PostgresError::internal_message(format!(
                    "slab {} is missing referenced object {}",
                    record.slab_id, id
                )));
            };
            if u64::from(loc.length) != size {
                return Err(PostgresError::internal_message(format!(
                    "slab {} object {} length mismatch",
                    record.slab_id, id
                )));
            }
            object_ids.push(id.to_hex());
            frame_indices.push(frame_index_col(loc.frame_index)?);
            frame_offsets.push(frame_offset_col(loc.offset_in_frame)?);
            sizes.push(size.to_i64("object size")?);
        }
        let slab_updated = tx
            .pg_exec(
                "UPDATE scope_vcs_slabs
                 SET wrapped_key = $4, frame_table = $5
                 WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3
                   AND (wrapped_key IS DISTINCT FROM $4 OR frame_table IS DISTINCT FROM $5)",
                vec![
                    record.repo_id.as_str().into(),
                    record.zone.as_str().into(),
                    record.slab_id.as_str().into(),
                    wrapped_key.to_vec().into(),
                    frame_table.to_vec().into(),
                ],
            )
            .await?
            .rows_affected()
            == 1;
        let objects_updated = if object_ids.is_empty() {
            0
        } else {
            tx.pg_exec(
                "UPDATE scope_vcs_objects AS object
                 SET slab_frame_index = loc.frame_index,
                     slab_frame_offset = loc.offset_in_frame
                 FROM unnest($4::text[], $5::integer[], $6::integer[], $7::bigint[])
                      AS loc(object_id, frame_index, offset_in_frame, size_bytes)
                 WHERE object.repo_id = $1 AND object.zone_id = $2
                   AND object.slab_id = $3 AND object.storage_kind = 'slab'
                   AND object.object_id = loc.object_id
                   AND object.size_bytes = loc.size_bytes
                   AND (
                     object.slab_frame_index IS DISTINCT FROM loc.frame_index
                     OR object.slab_frame_offset IS DISTINCT FROM loc.offset_in_frame
                   )",
                vec![
                    record.repo_id.as_str().into(),
                    record.zone.as_str().into(),
                    record.slab_id.as_str().into(),
                    object_ids.into(),
                    frame_indices.into(),
                    frame_offsets.into(),
                    sizes.into(),
                ],
            )
            .await?
            .rows_affected()
        };
        tx.commit().await?;
        Ok(NativeSlabBackfillCounts {
            slab_updated,
            objects_updated,
        })
    }

    pub async fn slab_location_coverage(
        &self,
        repo_id: &str,
        incarnation_id: &str,
    ) -> Result<NativeSlabLocationCoverage, PostgresError> {
        let slab_row = self
            .db
            .pg_one(
                "SELECT
                    COUNT(*)::bigint AS total_slabs,
                    COUNT(*) FILTER (WHERE s.wrapped_key IS NOT NULL AND s.frame_table IS NOT NULL)::bigint AS populated_slabs,
                    COUNT(*) FILTER (
                      WHERE s.wrapped_key IS NULL
                         OR s.frame_table IS NULL
                         OR EXISTS (
                           SELECT 1 FROM scope_vcs_objects o
                           WHERE o.repo_id = s.repo_id AND o.zone_id = s.zone_id
                             AND o.slab_id = s.slab_id AND o.storage_kind = 'slab'
                             AND (o.slab_frame_index IS NULL OR o.slab_frame_offset IS NULL)
                         )
                    )::bigint AS remaining_slabs,
                    COALESCE(SUM(octet_length(s.wrapped_key)), 0)::bigint AS wrapped_key_bytes,
                    COALESCE(SUM(octet_length(s.frame_table)), 0)::bigint AS frame_table_bytes
                 FROM scope_vcs_slabs s
                 WHERE s.repo_id = $1 AND s.incarnation_id = $2",
                vec![repo_id.into(), incarnation_id.into()],
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("slab coverage query returned no row"))?;
        let object_row = self
            .db
            .pg_one(
                "SELECT
                    COUNT(*)::bigint AS total_slab_objects,
                    COUNT(*) FILTER (
                      WHERE o.slab_frame_index IS NOT NULL AND o.slab_frame_offset IS NOT NULL
                    )::bigint AS populated_slab_objects
                 FROM scope_vcs_objects o
                 JOIN scope_vcs_slabs s
                   ON s.repo_id = o.repo_id AND s.zone_id = o.zone_id AND s.slab_id = o.slab_id
                 WHERE s.repo_id = $1 AND s.incarnation_id = $2 AND o.storage_kind = 'slab'",
                vec![repo_id.into(), incarnation_id.into()],
            )
            .await?
            .ok_or_else(|| {
                PostgresError::internal_message("object coverage query returned no row")
            })?;
        let total_slab_objects = object_row.u64("total_slab_objects", "slab object count")?;
        let populated_slab_objects =
            object_row.u64("populated_slab_objects", "populated slab object count")?;
        Ok(NativeSlabLocationCoverage {
            total_slabs: slab_row.u64("total_slabs", "slab count")?,
            populated_slabs: slab_row.u64("populated_slabs", "populated slab count")?,
            remaining_slabs: slab_row.u64("remaining_slabs", "remaining slab count")?,
            total_slab_objects,
            populated_slab_objects,
            remaining_objects: total_slab_objects.saturating_sub(populated_slab_objects),
            wrapped_key_bytes: slab_row.u64("wrapped_key_bytes", "wrapped key bytes")?,
            frame_table_bytes: slab_row.u64("frame_table_bytes", "frame table bytes")?,
        })
    }
}
