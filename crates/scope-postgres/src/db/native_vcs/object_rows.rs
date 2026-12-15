use super::commit::{NativeCommit, NativeObjectPayload, NativeObjectWrite};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::views::ZoneId;
use scope_vcs::DeltaOp;
use sea_orm::DatabaseTransaction;
use std::collections::BTreeSet;

pub(super) fn commit_ops(commit: &NativeCommit) -> impl Iterator<Item = (&ZoneId, &[DeltaOp])> {
    commit
        .zones
        .iter()
        .map(|zone| (&zone.zone, zone.ops.as_slice()))
}

pub(super) fn upserted_objects<'a>(
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a [DeltaOp])>,
) -> (Vec<String>, Vec<String>) {
    zones
        .into_iter()
        .flat_map(|(zone, ops)| {
            ops.iter().filter_map(move |op| match op {
                DeltaOp::Upsert { object_id, .. } => {
                    Some((zone.as_str().to_string(), object_id.to_hex()))
                }
                DeltaOp::Delete { .. } => None,
            })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .unzip()
}

pub(super) async fn require_zone_objects<'a>(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a [DeltaOp])>,
) -> Result<(), PostgresError> {
    let (zones, ids) = upserted_objects(zones);
    if ids.is_empty() {
        return Ok(());
    }
    let missing = tx
        .pg_one(
            "SELECT 1 AS missing
             FROM unnest($2::text[], $3::text[]) AS wanted(zone_id, object_id)
             WHERE NOT EXISTS (
               SELECT 1 FROM scope_vcs_objects object
               WHERE object.repo_id = $1 AND object.zone_id = wanted.zone_id
                 AND object.object_id = wanted.object_id
             )
             LIMIT 1",
            vec![repo_id.into(), zones.into(), ids.into()],
        )
        .await?;
    match missing {
        Some(_) => Err(PostgresError::conflict(
            "an object this change reuses was pruned before it landed; retry",
        )),
        None => Ok(()),
    }
}

pub(super) const MAX_SLAB_FRAME_INDEX: u32 = 16_777_215;

pub(super) fn frame_index_col(value: u32) -> Result<i32, PostgresError> {
    if value > MAX_SLAB_FRAME_INDEX {
        return Err(PostgresError::invalid_input(
            "slab frame index is out of range",
        ));
    }
    Ok(value as i32)
}

pub(super) fn frame_offset_col(value: u32) -> Result<i32, PostgresError> {
    i32::try_from(value)
        .map_err(|_| PostgresError::invalid_input("slab frame offset is out of range"))
}

pub(super) async fn write_objects(
    tx: &DatabaseTransaction,
    repo_id: &str,
    objects: &[NativeObjectWrite],
) -> Result<(), PostgresError> {
    if objects.is_empty() {
        return Ok(());
    }
    let mut zones = Vec::with_capacity(objects.len());
    let mut ids = Vec::with_capacity(objects.len());
    let mut kinds = Vec::with_capacity(objects.len());
    let mut slab_ids = Vec::with_capacity(objects.len());
    let mut inline = Vec::with_capacity(objects.len());
    let mut sizes = Vec::with_capacity(objects.len());
    let mut frame_indices = Vec::with_capacity(objects.len());
    let mut frame_offsets = Vec::with_capacity(objects.len());
    for object in objects {
        zones.push(object.zone.as_str().to_string());
        ids.push(object.object_id.to_hex());
        let (kind, slab_id, bytes, frame_index, frame_offset) = match &object.payload {
            NativeObjectPayload::Inline(bytes) => ("inline", String::new(), bytes.clone(), 0, 0),
            NativeObjectPayload::Slab(slab) => (
                "slab",
                slab.slab_id.clone(),
                Vec::new(),
                frame_index_col(slab.frame_index)?,
                frame_offset_col(slab.offset_in_frame)?,
            ),
        };
        kinds.push(kind.to_string());
        slab_ids.push(slab_id);
        inline.push(bytes);
        sizes.push(object.size_bytes.to_i64("object size")?);
        frame_indices.push(frame_index);
        frame_offsets.push(frame_offset);
    }
    tx.pg_run(
        "INSERT INTO scope_vcs_objects (
            repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes,
            slab_frame_index, slab_frame_offset
         )
         SELECT $1, o.zone_id, o.object_id, o.kind,
                CASE WHEN o.kind = 'slab' THEN o.slab_id END,
                CASE WHEN o.kind = 'inline' THEN o.inline_bytes END,
                o.size_bytes,
                CASE WHEN o.kind = 'slab' THEN o.frame_index END,
                CASE WHEN o.kind = 'slab' THEN o.frame_offset END
         FROM unnest(
                $2::text[], $3::text[], $4::text[], $5::text[], $6::bytea[], $7::bigint[],
                $8::integer[], $9::integer[]
              )
              AS o(
                zone_id, object_id, kind, slab_id, inline_bytes, size_bytes,
                frame_index, frame_offset
              )
         ON CONFLICT (repo_id, zone_id, object_id) DO NOTHING",
        vec![
            repo_id.into(),
            zones.into(),
            ids.into(),
            kinds.into(),
            slab_ids.into(),
            inline.into(),
            sizes.into(),
            frame_indices.into(),
            frame_offsets.into(),
        ],
    )
    .await
}
