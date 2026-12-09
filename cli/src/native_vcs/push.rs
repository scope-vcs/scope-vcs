use super::{
    checkout::Workspace,
    client::NativeRemote,
    fetch::{FetchStats, ViewContext},
    fsio::{detect_mode, mtime_nanos, read_content},
    marker::CachedFile,
    materialize::materialize,
    paths::workspace_file,
    scan::{ChangeKind, LocalChange, verified_scan},
    store::ZoneState,
};
use crate::error::CliError;
use scope_domain::{
    policy::ScopePath,
    views::{ViewId, ZoneId},
};
use scope_vcs::{
    ApplyRequest, ChangeId, CommittedZone, DeltaOp, ObjectId, PathRejection, PathRejectionReason,
    PrepareRequest, UploadedObject, ZoneDelta, authorize_path, blob_id, policy_digest,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(crate) struct LocalPolicyBlocked(pub String);

impl std::fmt::Display for LocalPolicyBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalPolicyBlocked {}

#[derive(Debug, Serialize)]
pub(crate) struct PushReport {
    pub change_id: ChangeId,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub operations: usize,
    pub uploaded_objects: Vec<ObjectId>,
    pub round_trips: usize,
}

pub(super) struct Staged {
    pub(super) ops: Vec<DeltaOp>,
    zones: BTreeMap<ScopePath, ZoneId>,
    files: BTreeMap<ScopePath, Option<CachedFile>>,
}

fn policy_rejection(
    workspace: &Workspace,
    view: &ViewId,
    change: &LocalChange,
) -> Option<PathRejection> {
    if workspace.labels_authoritative {
        return authorize_path(
            &workspace.config,
            view,
            &change.path,
            change.status != ChangeKind::Deleted,
        )
        .err();
    }
    let reason = if change.protected {
        PathRejectionReason::ProtectedPath
    } else if change.status != ChangeKind::Added
        && !workspace.config.views().reads_zone(view, &change.zone)
    {
        PathRejectionReason::OutsideView
    } else {
        return None;
    };
    Some(PathRejection {
        path: change.path.clone(),
        reason,
    })
}

pub(super) fn enforce_policy(
    workspace: &Workspace,
    view: &ViewId,
    changes: &[LocalChange],
) -> anyhow::Result<()> {
    let rejections = changes
        .iter()
        .filter_map(|change| policy_rejection(workspace, view, change))
        .collect::<Vec<_>>();
    if rejections.is_empty() {
        return Ok(());
    }
    let message = format!(
        "local policy blocks this push: {}",
        rejections
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    );
    let only_cached_labels = workspace.labels_authoritative
        && rejections
            .iter()
            .all(|rejection| rejection.reason == PathRejectionReason::OutsideView);
    if only_cached_labels {
        return Err(LocalPolicyBlocked(message).into());
    }
    Err(CliError::usage(message).into())
}

pub(super) fn stage(workspace: &Workspace, changes: &[LocalChange]) -> anyhow::Result<Staged> {
    let mut ops = Vec::with_capacity(changes.len());
    let mut zones = BTreeMap::new();
    let mut files = BTreeMap::new();
    for change in changes {
        zones.insert(change.path.clone(), change.zone.clone());
        if change.status == ChangeKind::Deleted {
            ops.push(DeltaOp::Delete {
                path: change.path.clone(),
            });
            files.insert(change.path.clone(), None);
            continue;
        }
        let file = workspace_file(&workspace.root, &change.path)?;
        let metadata = std::fs::symlink_metadata(&file)?;
        let mode = detect_mode(&metadata, change.content.map(|content| content.mode));
        let bytes = read_content(&file, mode)?;
        let object_id = blob_id(&bytes);
        workspace.store.put_object(&object_id, &bytes)?;
        ops.push(DeltaOp::Upsert {
            path: change.path.clone(),
            mode,
            object_id,
            size_bytes: bytes.len() as u64,
        });
        files.insert(
            change.path.clone(),
            Some(CachedFile {
                path: change.path.clone(),
                mtime_nanos: mtime_nanos(&metadata),
                size_bytes: metadata.len(),
                object_id,
                zone: change.zone.clone(),
                mode,
            }),
        );
    }
    Ok(Staged {
        ops: ZoneDelta::sorted_ops(ops),
        zones,
        files,
    })
}

fn labels_exact(workspace: &Workspace) -> bool {
    workspace.labels_authoritative
        || workspace
            .config
            .views()
            .view_zones(&workspace.marker.view)
            .len()
            == 1
}

fn fast_forwarded(
    workspace: &Workspace,
    staged: &Staged,
    committed: &BTreeMap<ZoneId, CommittedZone>,
    server_policy_digest: &str,
) -> anyhow::Result<bool> {
    let multi_zone_view = workspace
        .config
        .views()
        .view_zones(&workspace.marker.view)
        .len()
        > 1;
    if multi_zone_view
        && (server_policy_digest.is_empty()
            || server_policy_digest != policy_digest(&workspace.config))
    {
        return Ok(false);
    }
    let staged_zones = staged
        .ops
        .iter()
        .map(|op| {
            staged
                .zones
                .get(op.path())
                .cloned()
                .unwrap_or_else(|| workspace.config.label_for_path(op.path()))
        })
        .collect::<BTreeSet<_>>();
    let committed_zones = committed.keys().cloned().collect::<BTreeSet<_>>();
    if staged_zones != committed_zones {
        return Ok(false);
    }
    for (zone, committed) in committed {
        let cached = workspace.marker.frontier.get(zone).copied().unwrap_or(0);
        let stored = workspace
            .store
            .zone_state(zone)?
            .map_or(0, |state| state.head_seq);
        if stored != cached
            || committed.parent_seq != cached
            || committed.zone_seq != cached.saturating_add(1)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Settle<'a> {
    applied: &'a BTreeMap<ZoneId, u64>,
    committed: &'a BTreeMap<ZoneId, CommittedZone>,
    policy_digest: &'a str,
    pushed_added: bool,
    change_id: ChangeId,
    message: &'a str,
}

fn settle_with_server(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    staged: &Staged,
    files: &mut Vec<CachedFile>,
    settle: Settle<'_>,
) -> anyhow::Result<()> {
    let rebased = !fast_forwarded(workspace, staged, settle.committed, settle.policy_digest)?;
    let exact = labels_exact(workspace);
    if !rebased && (exact || !settle.pushed_added) {
        advance_store(workspace, staged, settle.change_id, settle.message)?;
    }
    let behind = settle
        .applied
        .iter()
        .any(|(zone, head)| workspace.marker.frontier.get(zone).copied().unwrap_or(0) != *head);
    if !rebased && (exact || (!settle.pushed_added && !behind)) {
        return Ok(());
    }
    let view = workspace.marker.view.clone();
    let context = ViewContext {
        remote,
        store: &workspace.store,
        views: workspace.config.views(),
        view: &view,
    };
    let mut stats = FetchStats::default();
    let synced = context.sync(&mut stats)?;
    let (frontier, entries) = context.snapshot()?;
    if rebased
        || synced
            .delta_changes
            .iter()
            .any(|delta_change| *delta_change != settle.change_id)
    {
        context.ensure_objects(&entries, &mut stats)?;
        *files = materialize(&workspace.root, &workspace.store, files, &entries)?.files;
    } else {
        let zones = entries
            .into_iter()
            .map(|entry| (entry.path().clone(), entry.zone))
            .collect::<BTreeMap<_, _>>();
        for file in files.iter_mut() {
            if let Some(zone) = zones.get(&file.path) {
                file.zone = zone.clone();
            }
        }
    }
    workspace.marker.frontier = frontier;
    Ok(())
}

pub(crate) fn push_workspace(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    message: &str,
) -> anyhow::Result<PushReport> {
    let scanned = verified_scan(&workspace.root, &workspace.marker.files, &|path| {
        workspace.added_zone(path)
    })?;
    if scanned.changes.is_empty() {
        return Err(CliError::usage("nothing to push; the workspace is clean").into());
    }
    enforce_policy(workspace, &workspace.marker.view, &scanned.changes)?;
    let staged = stage(workspace, &scanned.changes)?;
    let view = workspace.marker.view.clone();
    let prepared = remote.prepare(
        &view,
        &PrepareRequest {
            expected_incarnation_id: workspace.marker.incarnation_id.clone(),
            expected_zone_seqs: workspace.marker.frontier.clone(),
            ops: staged.ops.clone(),
        },
    )?;
    let uploaded_objects = prepared
        .missing_object_ids
        .iter()
        .map(|id| {
            Ok(UploadedObject {
                object_id: *id,
                bytes: workspace.store.read_object(id)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let applied = remote.apply(
        &view,
        ApplyRequest {
            ticket_id: prepared.ticket_id,
            message: message.to_string(),
            ops: staged.ops.clone(),
            uploaded_objects,
        },
    )?;
    let pushed_added = scanned
        .changes
        .iter()
        .any(|change| change.status == ChangeKind::Added);
    let mut by_path = workspace
        .marker
        .files
        .iter()
        .filter(|file| !staged.files.contains_key(&file.path))
        .map(|file| (file.path.clone(), file.clone()))
        .collect::<BTreeMap<_, _>>();
    for refreshed in scanned.refreshed {
        if let Some(slot) = by_path.get_mut(&refreshed.path) {
            *slot = refreshed;
        }
    }
    for file in staged.files.values().flatten() {
        by_path.insert(file.path.clone(), file.clone());
    }
    let mut files = by_path.into_values().collect::<Vec<_>>();
    settle_with_server(
        remote,
        workspace,
        &staged,
        &mut files,
        Settle {
            applied: &applied.frontier,
            committed: &applied.committed_zones,
            policy_digest: &applied.policy_digest,
            pushed_added,
            change_id: applied.change_id,
            message,
        },
    )?;
    workspace.marker.set_files(files);
    workspace.marker.change_id = Some(applied.change_id);
    workspace
        .store
        .record_provenance(&workspace.marker.frontier, Some(applied.change_id))?;
    workspace.marker.save(&workspace.root, &workspace.store)?;
    Ok(PushReport {
        change_id: applied.change_id,
        frontier: workspace.marker.frontier.clone(),
        operations: staged.ops.len(),
        uploaded_objects: prepared.missing_object_ids,
        round_trips: remote.round_trips(),
    })
}

fn advance_store(
    workspace: &mut Workspace,
    staged: &Staged,
    change_id: ChangeId,
    message: &str,
) -> anyhow::Result<()> {
    let mut by_zone = BTreeMap::<ZoneId, Vec<DeltaOp>>::new();
    for op in &staged.ops {
        let zone = staged
            .zones
            .get(op.path())
            .cloned()
            .unwrap_or_else(|| workspace.config.label_for_path(op.path()));
        by_zone.entry(zone).or_default().push(op.clone());
    }
    for (zone, ops) in by_zone {
        let expected = workspace.marker.frontier.get(&zone).copied().unwrap_or(0);
        let full = workspace.config.views().is_full(&workspace.marker.view);
        let advanced = workspace.store.update_zone_state(&zone, |current| {
            let mut state = current.unwrap_or(ZoneState {
                complete: full,
                ..ZoneState::default()
            });
            if state.head_seq != expected {
                return Ok((None, false));
            }
            let delta = ZoneDelta {
                zone_seq: expected + 1,
                change_id,
                parent_seq: expected,
                author_id: String::new(),
                message: message.to_string(),
                occurred_at_unix: 0,
                ops: ZoneDelta::sorted_ops(ops),
            };
            if state.apply(&delta, true).is_ok() {
                Ok((Some(state), true))
            } else {
                Ok((None, false))
            }
        })?;
        if advanced {
            workspace.marker.frontier.insert(zone, expected + 1);
        }
    }
    Ok(())
}
