use super::commit::{NativeCommit, NativeObjectPayload, NativeObjectWrite};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::pg_statement};
use crate::error::PostgresError;
use scope_domain::views::ZoneId;
use scope_vcs::DeltaOp;
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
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

pub(super) fn missing_object_query<'a>(
    repo_id: &str,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a [DeltaOp])>,
) -> Option<Statement> {
    let (zones, ids) = upserted_objects(zones);
    if ids.is_empty() {
        return None;
    }
    Some(pg_statement(
        "SELECT 1 AS missing
             FROM unnest($2::text[], $3::text[]) AS wanted(zone_id, object_id)
             LEFT JOIN LATERAL (
               SELECT 1 AS found FROM scope_vcs_objects object
               WHERE object.repo_id = $1 AND object.zone_id = wanted.zone_id
                 AND object.object_id = wanted.object_id
               LIMIT 1
             ) stored ON TRUE
             WHERE stored.found IS NULL
             LIMIT 1",
        vec![repo_id.into(), zones.into(), ids.into()],
    ))
}

pub(super) async fn require_zone_objects<'a>(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a [DeltaOp])>,
) -> Result<(), PostgresError> {
    let Some(query) = missing_object_query(repo_id, zones) else {
        return Ok(());
    };
    match tx.query_one_raw(query).await? {
        Some(_) => Err(PostgresError::conflict(
            "an object this change reuses was pruned before it landed; retry",
        )),
        None => Ok(()),
    }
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
    for object in objects {
        zones.push(object.zone.as_str().to_string());
        ids.push(object.object_id.to_hex());
        let (kind, slab_id, bytes) = match &object.payload {
            NativeObjectPayload::Inline(bytes) => ("inline", String::new(), bytes.clone()),
            NativeObjectPayload::Slab(slab_id) => ("slab", slab_id.clone(), Vec::new()),
        };
        kinds.push(kind.to_string());
        slab_ids.push(slab_id);
        inline.push(bytes);
        sizes.push(object.size_bytes.to_i64("object size")?);
    }
    tx.pg_run(
        "INSERT INTO scope_vcs_objects (
            repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes
         )
         SELECT $1, o.zone_id, o.object_id, o.kind,
                CASE WHEN o.kind = 'slab' THEN o.slab_id END,
                CASE WHEN o.kind = 'inline' THEN o.inline_bytes END,
                o.size_bytes
         FROM unnest($2::text[], $3::text[], $4::text[], $5::text[], $6::bytea[], $7::bigint[])
              AS o(zone_id, object_id, kind, slab_id, inline_bytes, size_bytes)
         ON CONFLICT (repo_id, zone_id, object_id) DO NOTHING",
        vec![
            repo_id.into(),
            zones.into(),
            ids.into(),
            kinds.into(),
            slab_ids.into(),
            inline.into(),
            sizes.into(),
        ],
    )
    .await
}
