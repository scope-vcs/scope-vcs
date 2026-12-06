use crate::{
    delta::{DeltaOp, ZoneDelta},
    error::VcsError,
    id::ChangeId,
    manifest::{ZoneEntry, ZoneManifest},
};
use scope_domain::{
    policy::ScopePath,
    views::{Views, ZoneId},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferContext {
    pub change_id: ChangeId,
    pub author_id: String,
    pub message: String,
    pub occurred_at_unix: i64,
    pub source_head_seq: u64,
    pub target_head_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneTransfer {
    pub source_zone: ZoneId,
    pub source_delta: ZoneDelta,
    pub target_zone: ZoneId,
    pub target_delta: ZoneDelta,
}

pub struct ZoneSide<'a> {
    pub zone: &'a ZoneId,
    pub manifest: &'a ZoneManifest,
}

pub fn promote_paths(
    views: &Views,
    source: ZoneSide<'_>,
    target: ZoneSide<'_>,
    paths: &[ScopePath],
    context: &TransferContext,
) -> Result<ZoneTransfer, VcsError> {
    if !views.narrows_zone(source.zone, target.zone) || source.zone == target.zone {
        return Err(VcsError::InvalidTransfer(format!(
            "promotion from {} to {} must widen visibility",
            source.zone, target.zone
        )));
    }
    transfer(views, source, target, paths, context)
}

pub fn redact_paths(
    views: &Views,
    source: ZoneSide<'_>,
    target: ZoneSide<'_>,
    paths: &[ScopePath],
    context: &TransferContext,
) -> Result<ZoneTransfer, VcsError> {
    if !views.narrows_zone(target.zone, source.zone) || source.zone == target.zone {
        return Err(VcsError::InvalidTransfer(format!(
            "redaction from {} to {} must narrow visibility",
            source.zone, target.zone
        )));
    }
    transfer(views, source, target, paths, context)
}

fn transfer(
    views: &Views,
    source: ZoneSide<'_>,
    target: ZoneSide<'_>,
    paths: &[ScopePath],
    context: &TransferContext,
) -> Result<ZoneTransfer, VcsError> {
    if !views.has_zone(source.zone) || !views.has_zone(target.zone) {
        return Err(VcsError::InvalidTransfer("unknown zone".into()));
    }
    let selected = select_entries(source.manifest, paths)?;
    if let Some(taken) = selected
        .iter()
        .find(|entry| target.manifest.get(&entry.path).is_some())
    {
        return Err(VcsError::OverlappingPath(taken.path.clone()));
    }
    let source_ops = selected
        .iter()
        .map(|entry| DeltaOp::Delete {
            path: entry.path.clone(),
        })
        .collect();
    let target_ops = selected
        .iter()
        .map(|entry| DeltaOp::Upsert {
            path: entry.path.clone(),
            mode: entry.mode,
            object_id: entry.object_id,
            size_bytes: entry.size_bytes,
        })
        .collect();
    let source_delta = delta(context, context.source_head_seq, source_ops);
    let target_delta = delta(context, context.target_head_seq, target_ops);
    source.manifest.apply_delta(&source_delta)?;
    target.manifest.apply_delta(&target_delta)?;
    Ok(ZoneTransfer {
        source_zone: source.zone.clone(),
        source_delta,
        target_zone: target.zone.clone(),
        target_delta,
    })
}

fn delta(context: &TransferContext, parent_seq: u64, ops: Vec<DeltaOp>) -> ZoneDelta {
    ZoneDelta {
        zone_seq: parent_seq.saturating_add(1),
        change_id: context.change_id,
        parent_seq,
        author_id: context.author_id.clone(),
        message: context.message.clone(),
        occurred_at_unix: context.occurred_at_unix,
        ops: ZoneDelta::sorted_ops(ops),
    }
}

fn select_entries<'a>(
    manifest: &'a ZoneManifest,
    paths: &[ScopePath],
) -> Result<Vec<&'a ZoneEntry>, VcsError> {
    let mut selected = Vec::new();
    for path in paths {
        let prefix = format!("{}/", path.as_str().trim_end_matches('/'));
        let before = selected.len();
        selected.extend(
            manifest
                .entries()
                .iter()
                .filter(|entry| &entry.path == path || entry.path.as_str().starts_with(&prefix)),
        );
        if selected.len() == before {
            return Err(VcsError::InvalidTransfer(format!(
                "{path} has no files in the source zone"
            )));
        }
    }
    selected.sort_by(|left, right| left.path.cmp(&right.path));
    selected.dedup_by(|left, right| left.path == right.path);
    Ok(selected)
}
