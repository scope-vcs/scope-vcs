use super::{Cursor, Report, ZoneInventory, statement};
use crate::db::{NativeZoneOps, native_vcs::rows::mode_code};
use anyhow::Result;
use scope_domain::{repo_config::RepoConfig, views::ViewId};
use scope_vcs::{ChangeId, DeltaOp, ZoneEntry, ZoneManifest, chunked_manifest_root, manifest_id};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult};
use std::collections::BTreeMap;

pub(super) async fn check(
    tx: &DatabaseTransaction,
    report: &mut Report,
    config: &RepoConfig,
) -> Result<()> {
    let frontiers = tx.query_all_raw(statement(
        "SELECT f.zone_id, f.head_seq, f.last_change_id, f.last_repo_seq, f.history_floor_seq,
                m.manifest_id, m.entry_count, m.layout
         FROM scope_vcs_zone_frontiers f LEFT JOIN scope_vcs_zone_manifests m USING (repo_id, zone_id)
         WHERE f.repo_id = $1 ORDER BY f.zone_id",
        vec![report.repo_id.as_str().into()])).await?;
    for row in frontiers {
        let zone: String = row.try_get("", "zone_id")?;
        let mut inventory = ZoneInventory {
            head: row.try_get("", "head_seq")?,
            last_change_id: row.try_get("", "last_change_id")?,
            history_floor: row.try_get("", "history_floor_seq")?,
            manifest_id: row.try_get("", "manifest_id")?,
            ..Default::default()
        };
        history(
            tx,
            report,
            &zone,
            &mut inventory,
            row.try_get("", "last_repo_seq")?,
        )
        .await?;
        manifest(tx, report, &zone, &row, &inventory).await?;
        match super::archive::coverage(tx, &report.repo_id, &super::zone(zone.clone())?).await {
            Ok(coverage) => inventory.coverage = Some(coverage),
            Err(error) => report
                .corrupt
                .record(format!("{zone} archive coverage {error}")),
        }
        report.zones.insert(zone, inventory);
    }
    let mut split_changes = Cursor::open(
        tx,
        "split_changes",
        128,
        "SELECT repo_seq FROM scope_vcs_delta_log WHERE repo_id = $1
         GROUP BY repo_seq HAVING min(change_id) <> max(change_id)",
        vec![report.repo_id.as_str().into()],
    )
    .await?;
    while let Some(row) = split_changes.next(tx).await? {
        let seq: i64 = row.try_get("", "repo_seq")?;
        report
            .corrupt
            .record(format!("different change IDs at repository sequence {seq}"));
    }
    locations(tx, report).await?;
    requests(tx, report, config).await
}

async fn locations(tx: &DatabaseTransaction, report: &mut Report) -> Result<()> {
    let mut rows = Cursor::open(tx, "locations", 512,
        "SELECT o.zone_id, o.object_id, o.size_bytes, o.slab_id,
                (o.slab_id IS NOT NULL AND s.incarnation_id IS DISTINCT FROM $2) AS missing_slab,
                NOT EXISTS (SELECT 1 FROM scope_vcs_path_versions v
                            WHERE (v.repo_id,v.zone_id,v.object_id) = (o.repo_id,o.zone_id,o.object_id))
                AND NOT EXISTS (SELECT 1 FROM scope_vcs_request_objects p
                                WHERE (p.repo_id,p.zone_id,p.object_id) = (o.repo_id,o.zone_id,o.object_id))
                AS unreferenced
         FROM scope_vcs_objects o LEFT JOIN scope_vcs_slabs s USING (repo_id,zone_id,slab_id)
         WHERE o.repo_id = $1", vec![report.repo_id.as_str().into(),report.incarnation_id.as_str().into()]).await?;
    while let Some(row) = rows.next(tx).await? {
        let zone: String = row.try_get("", "zone_id")?;
        let id: String = row.try_get("", "object_id")?;
        report.logical_bytes += u64::try_from(row.try_get::<i64>("", "size_bytes")?)?;
        if row.try_get("", "missing_slab")? {
            let slab: String = row.try_get("", "slab_id")?;
            report
                .missing
                .record(format!("{zone} blob {id} slab row {slab}"));
        }
        if row.try_get("", "unreferenced")? {
            report.unreferenced.record(format!("{zone} blob {id}"));
        }
    }
    for row in tx
        .query_all_raw(statement(
            "SELECT zone_id FROM scope_vcs_delta_log WHERE repo_id = $1
         UNION SELECT zone_id FROM scope_vcs_path_versions WHERE repo_id = $1
         EXCEPT SELECT zone_id FROM scope_vcs_zone_frontiers WHERE repo_id = $1",
            vec![report.repo_id.as_str().into()],
        ))
        .await?
    {
        let zone: String = row.try_get("", "zone_id")?;
        report.missing.record(format!("{zone} frontier"));
    }
    Ok(())
}

fn gap(report: &mut Report, zone: &str, inventory: &mut ZoneInventory, start: i64, end: i64) {
    if start > end {
        return;
    }
    inventory.gaps.push((start, end));
    if end > inventory.history_floor {
        let first = start.max(inventory.history_floor + 1);
        report
            .missing
            .record(format!("{zone} deltas {first}..={end}"));
    }
}

async fn history(
    tx: &DatabaseTransaction,
    report: &mut Report,
    zone: &str,
    inventory: &mut ZoneInventory,
    last_repo_seq: i64,
) -> Result<()> {
    let values = || vec![report.repo_id.clone().into(), zone.into()];
    let mut versions = Cursor::open(tx, "versions", 512,
        "SELECT v.*, o.size_bytes AS stored_size,
                max(zone_seq) OVER (PARTITION BY path) AS latest
         FROM scope_vcs_path_versions v LEFT JOIN scope_vcs_objects o USING (repo_id, zone_id, object_id)
         WHERE v.repo_id = $1 AND v.zone_id = $2 ORDER BY zone_seq, path COLLATE \"C\"",
        values()).await?;
    let mut deltas = Cursor::open(
        tx,
        "deltas",
        16,
        "SELECT zone_seq, repo_seq, change_id, parent_seq, ops_json FROM scope_vcs_history
         WHERE repo_id = $1 AND zone_id = $2 ORDER BY zone_seq",
        values(),
    )
    .await?;
    let mut version = versions.next(tx).await?;
    let mut previous: i64 = 0;
    let mut previous_repo_seq = 0;
    while let Some(row) = deltas.next(tx).await? {
        let seq: i64 = row.try_get("", "zone_seq")?;
        let repo_seq: i64 = row.try_get("", "repo_seq")?;
        let change: String = row.try_get("", "change_id")?;
        inventory.earliest_delta.get_or_insert(seq);
        gap(report, zone, inventory, previous.saturating_add(1), seq - 1);
        previous = seq;
        if seq > inventory.head
            || row.try_get::<i64>("", "parent_seq")? != seq - 1
            || repo_seq <= previous_repo_seq
            || ChangeId::from_hex(&change).is_err()
            || (seq == inventory.head
                && (Some(&change) != inventory.last_change_id.as_ref()
                    || last_repo_seq != repo_seq))
        {
            report
                .corrupt
                .record(format!("{zone} delta identity at {seq}"));
        }
        previous_repo_seq = repo_seq;
        let ops = serde_json::from_value::<Vec<DeltaOp>>(row.try_get("", "ops_json")?);
        let ops = match ops {
            Ok(ops) => ops.into_iter(),
            Err(_) => {
                report
                    .corrupt
                    .record(format!("{zone} invalid delta at {seq}"));
                Vec::new().into_iter()
            }
        };
        let mut ops = ops.peekable();
        while let Some(v) = &version {
            let at: i64 = v.try_get("", "zone_seq")?;
            if at > seq {
                break;
            }
            check_version(v, report, zone, inventory, at)?;
            if at == seq {
                let path: String = v.try_get("", "path")?;
                while let Some(op) = ops.next_if(|op| op.path().as_str() < path.as_str()) {
                    missing_version(report, zone, seq, op);
                }
                let op = ops.next_if(|op| op.path().as_str() == path.as_str());
                if !matches_version(v, op.as_ref())? {
                    report
                        .corrupt
                        .record(format!("{zone} delta/path mismatch at {at}"));
                }
            }
            version = versions.next(tx).await?;
        }
        for op in ops {
            missing_version(report, zone, seq, op);
        }
    }
    if previous < inventory.head {
        gap(report, zone, inventory, previous + 1, inventory.head);
    }
    while let Some(v) = version {
        check_version(&v, report, zone, inventory, v.try_get("", "zone_seq")?)?;
        version = versions.next(tx).await?;
    }
    Ok(())
}

fn missing_version(report: &mut Report, zone: &str, seq: i64, op: DeltaOp) {
    let target = match op {
        DeltaOp::Upsert { object_id, .. } => format!("blob {object_id}"),
        DeltaOp::Delete { .. } => "deletion".into(),
    };
    report
        .missing
        .record(format!("{zone} path version at {seq} for {target}"));
}

fn check_version(
    row: &QueryResult,
    report: &mut Report,
    zone: &str,
    inventory: &mut ZoneInventory,
    seq: i64,
) -> Result<()> {
    inventory.path_versions += 1;
    if seq > inventory.head
        || row.try_get::<bool>("", "is_latest")? != (seq == row.try_get::<i64>("", "latest")?)
    {
        report
            .corrupt
            .record(format!("{zone} path version sequence at {seq}"));
    }
    if let Some(id) = row.try_get::<Option<String>>("", "object_id")? {
        match row.try_get::<Option<i64>>("", "stored_size")? {
            None => report
                .missing
                .record(format!("{zone} path version at {seq} blob {id}")),
            Some(size) if size != row.try_get::<i64>("", "size_bytes")? => report
                .corrupt
                .record(format!("{zone} path version at {seq} size of {id}")),
            Some(_) => {}
        }
    }
    Ok(())
}

fn matches_version(row: &QueryResult, op: Option<&DeltaOp>) -> Result<bool> {
    Ok(match op {
        Some(DeltaOp::Delete { path }) => {
            row.try_get::<bool>("", "deleted")?
                && row.try_get::<String>("", "path")? == path.as_str()
        }
        Some(DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        }) => {
            !row.try_get::<bool>("", "deleted")?
                && row.try_get::<String>("", "path")? == path.as_str()
                && row.try_get::<i16>("", "mode")? == mode_code(*mode)
                && row.try_get::<String>("", "object_id")? == object_id.to_hex()
                && u64::try_from(row.try_get::<i64>("", "size_bytes")?)? == *size_bytes
        }
        None => false,
    })
}

async fn manifest(
    tx: &DatabaseTransaction,
    report: &mut Report,
    zone: &str,
    row: &QueryResult,
    inventory: &ZoneInventory,
) -> Result<()> {
    let Some(expected) = &inventory.manifest_id else {
        if inventory.head > 0 {
            report.missing.record(format!("{zone} manifest"));
        }
        return Ok(());
    };
    let chunked = row.try_get::<String>("", "layout")? == "chunked";
    let values = || vec![report.repo_id.clone().into(), zone.into()];
    let mut parts = Cursor::open(
        tx,
        "parts",
        4,
        "SELECT chunk_key, chunk_id, entry_count, chunk_bytes,
                lead(chunk_key) OVER (ORDER BY chunk_key) AS next_key
         FROM scope_vcs_manifest_chunks WHERE repo_id = $1 AND zone_id = $2
         UNION ALL
         SELECT NULL, manifest_id, entry_count, manifest_bytes, NULL
         FROM scope_vcs_zone_manifests WHERE repo_id = $1 AND zone_id = $2 AND layout = 'whole'
         ORDER BY chunk_key",
        values(),
    )
    .await?;
    let mut live = Cursor::open(
        tx,
        "live_paths",
        512,
        "SELECT path, mode, object_id, size_bytes, deleted FROM scope_vcs_path_versions
         WHERE repo_id = $1 AND zone_id = $2 AND is_latest AND NOT deleted
         ORDER BY path COLLATE \"C\"",
        values(),
    )
    .await?;
    let mut current = live.next(tx).await?;
    let mut ids = Vec::new();
    let mut total = 0;
    while let Some(part) = parts.next(tx).await? {
        let key: Option<String> = part.try_get("", "chunk_key")?;
        let next: Option<String> = part.try_get("", "next_key")?;
        let bytes: Vec<u8> = part.try_get("", "chunk_bytes")?;
        let id = manifest_id(&bytes);
        if chunked != key.is_some()
            || (chunked && ids.is_empty() && key.as_deref() != Some(""))
            || id.to_hex() != part.try_get::<String>("", "chunk_id")?
        {
            report
                .corrupt
                .record(format!("{zone} manifest part {} identity", ids.len()));
        }
        ids.push(id);
        let Ok(decoded) = ZoneManifest::decode_canonical(&bytes) else {
            report
                .corrupt
                .record(format!("{zone} manifest part {id} encoding"));
            continue;
        };
        if decoded.len() as i64 != part.try_get::<i64>("", "entry_count")? {
            report
                .corrupt
                .record(format!("{zone} manifest part {id} count"));
        }
        total += decoded.len() as i64;
        for ZoneEntry {
            path,
            mode,
            object_id,
            size_bytes,
        } in decoded.into_entries()
        {
            if key.as_deref().is_some_and(|k| path.as_str() < k)
                || next.as_deref().is_some_and(|k| path.as_str() >= k)
            {
                report
                    .corrupt
                    .record(format!("{zone} misplaced manifest entry {object_id}"));
            }
            let op = DeltaOp::Upsert {
                path,
                mode,
                object_id,
                size_bytes,
            };
            if let Some(v) = &current {
                if !matches_version(v, Some(&op))? {
                    report
                        .corrupt
                        .record(format!("{zone} manifest/latest mismatch for {object_id}"));
                }
                current = live.next(tx).await?;
            } else {
                report
                    .missing
                    .record(format!("{zone} latest path for manifest blob {object_id}"));
            }
        }
    }
    if current.is_some() {
        report
            .missing
            .record(format!("{zone} manifest entries for live paths"));
        live.close(tx).await?;
    }
    if ids.is_empty() {
        report.missing.record(format!("{zone} manifest chunks"));
    } else if total != row.try_get::<i64>("", "entry_count")?
        || (chunked && chunked_manifest_root(&ids).to_hex() != *expected)
    {
        report
            .corrupt
            .record(format!("{zone} manifest root or entry count"));
    }
    Ok(())
}

async fn requests(
    tx: &DatabaseTransaction,
    report: &mut Report,
    config: &RepoConfig,
) -> Result<()> {
    let mut heads = Cursor::open(
        tx,
        "missing_heads",
        512,
        "SELECT q.id, q.head_oid FROM scope_requests q
         WHERE q.repo_id = $1 AND q.pushed_at_unix IS NOT NULL
           AND q.closed_at_unix IS NULL AND q.merged_at_unix IS NULL
           AND NOT EXISTS (
             SELECT 1 FROM scope_vcs_request_revisions r
             WHERE r.repo_id = q.repo_id AND r.request_id = q.id AND r.head_oid = q.head_oid
           )",
        vec![report.repo_id.as_str().into()],
    )
    .await?;
    while let Some(row) = heads.next(tx).await? {
        let request: String = row.try_get("", "id")?;
        let head: String = row.try_get("", "head_oid")?;
        report
            .missing
            .record(format!("request {request} revision {head}"));
    }
    let mut misplaced = Cursor::open(
        tx,
        "misplaced_pins",
        512,
        "SELECT p.revision_id, p.object_id FROM scope_vcs_request_objects p
         LEFT JOIN scope_vcs_request_revisions r ON r.revision_id = p.revision_id
         WHERE p.repo_id = $1 AND r.repo_id IS DISTINCT FROM p.repo_id",
        vec![report.repo_id.as_str().into()],
    )
    .await?;
    while let Some(row) = misplaced.next(tx).await? {
        let revision: String = row.try_get("", "revision_id")?;
        let id: String = row.try_get("", "object_id")?;
        report
            .corrupt
            .record(format!("orphan pin for revision {revision} blob {id}"));
    }
    let mut revisions = Cursor::open(tx, "revisions", 16,
        "SELECT q.audience,r.revision_id, r.ops_json, r.base_ops_json, r.base_zone_seqs_json,
                (q.merged_at_unix IS NULL AND q.closed_at_unix IS NULL AND q.head_oid = r.head_oid) AS active,
                q.repo_id = r.repo_id AS same_repo,
                COALESCE((
                    SELECT jsonb_agg(jsonb_build_array(p.zone_id, p.object_id, o.size_bytes))
                    FROM scope_vcs_request_objects p
                    LEFT JOIN scope_vcs_objects o USING (repo_id, zone_id, object_id)
                    WHERE p.revision_id = r.revision_id AND p.repo_id = r.repo_id
                ), '[]'::jsonb) AS pins
         FROM scope_vcs_request_revisions r JOIN scope_requests q ON q.id = r.request_id
         WHERE r.repo_id = $1", vec![report.repo_id.as_str().into()]).await?;
    while let Some(row) = revisions.next(tx).await? {
        let revision: String = row.try_get("", "revision_id")?;
        if !row.try_get::<bool>("", "same_repo")? {
            report
                .corrupt
                .record(format!("repository mismatch for revision {revision}"));
        }
        if serde_json::from_value::<BTreeMap<scope_domain::views::ZoneId, u64>>(
            row.try_get("", "base_zone_seqs_json")?,
        )
        .is_err()
        {
            report
                .corrupt
                .record(format!("invalid base frontier for revision {revision}"));
        }
        let pins: Vec<(String, String, Option<u64>)> =
            serde_json::from_value(row.try_get("", "pins")?)?;
        let view = ViewId::parse(&row.try_get::<String>("", "audience")?)?;
        let mut authorized = true;
        let mut expected = BTreeMap::new();
        for column in ["base_ops_json", "ops_json"] {
            let Ok(zones) = serde_json::from_value::<NativeZoneOps>(row.try_get("", column)?)
            else {
                report
                    .corrupt
                    .record(format!("invalid {column} for revision {revision}"));
                continue;
            };
            for (zone, ops) in zones {
                for op in ops {
                    authorized &= scope_vcs::authorize_op(config, &view, &op)
                        .is_ok_and(|current| current == zone);
                    if let DeltaOp::Upsert {
                        object_id,
                        size_bytes,
                        ..
                    } = op
                        && expected
                            .insert((zone.to_string(), object_id.to_hex()), size_bytes)
                            .is_some_and(|size| size != size_bytes)
                    {
                        report.corrupt.record(format!(
                            "{zone} conflicting sizes for revision {revision} blob {object_id}"
                        ));
                    }
                }
            }
        }
        for (zone, id, size) in pins {
            report.request_pins += 1;
            let wanted = expected.remove(&(zone.clone(), id.clone()));
            if size.is_none() {
                report
                    .missing
                    .record(format!("{zone} revision {revision} blob {id}"));
            } else if size != wanted {
                report
                    .corrupt
                    .record(format!("{zone} revision {revision} pin or size {id}"));
            }
        }
        if row.try_get::<bool>("", "active")? {
            report.open_request_heads += 1;
            if !authorized {
                report.invalidated_request_heads += 1;
                continue;
            }
            for (zone, id) in expected.into_keys() {
                report
                    .missing
                    .record(format!("{zone} revision {revision} pin {id}"));
            }
        }
    }
    Ok(())
}
