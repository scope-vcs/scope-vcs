use super::{
    checkout::Workspace,
    client::NativeRemote,
    fsio::{detect_mode, mtime_nanos, read_content},
    marker::CachedFile,
    paths::workspace_file,
    scan::{ChangeKind, LocalChange, scan},
    store::ZoneState,
};
use crate::error::CliError;
use scope_domain::views::ZoneId;
use scope_vcs::{
    ApplyMode, ApplyRequest, CandidateObject, ChangeId, DeltaOp, ObjectId, PrepareRequest,
    RequestScope, UploadedObject, ZoneDelta, chunking::blob_id,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct PushReport {
    pub change_id: ChangeId,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub operations: usize,
    pub candidate_objects: usize,
    pub uploaded_objects: Vec<ObjectId>,
    pub round_trips: usize,
}

struct Staged {
    ops: Vec<DeltaOp>,
    files: BTreeMap<scope_domain::policy::ScopePath, Option<CachedFile>>,
}

fn enforce_policy(workspace: &Workspace, changes: &[LocalChange]) -> anyhow::Result<()> {
    let rejections = changes
        .iter()
        .filter_map(|change| {
            let zone = workspace.config.label_for_path(&change.path);
            RequestScope {
                repo_config: &workspace.config,
                view: &workspace.marker.view,
                zone: &zone,
            }
            .check_path(&change.path)
            .err()
            .map(|rejection| rejection.to_string())
        })
        .collect::<Vec<_>>();
    if rejections.is_empty() {
        return Ok(());
    }
    Err(CliError::usage(format!(
        "local policy blocks this push: {}",
        rejections.join("; ")
    ))
    .into())
}

fn stage(workspace: &Workspace, changes: &[LocalChange]) -> anyhow::Result<Staged> {
    let mut ops = Vec::with_capacity(changes.len());
    let mut files = BTreeMap::new();
    for change in changes {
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
                zone: workspace.config.label_for_path(&change.path),
                mode,
            }),
        );
    }
    Ok(Staged {
        ops: ZoneDelta::sorted_ops(ops),
        files,
    })
}

pub fn push_workspace(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    message: &str,
) -> anyhow::Result<PushReport> {
    let scanned = scan(&workspace.root, &workspace.marker.files, &workspace.config)?;
    if scanned.changes.is_empty() {
        return Err(CliError::usage("nothing to push; the workspace is clean").into());
    }
    enforce_policy(workspace, &scanned.changes)?;
    let staged = stage(workspace, &scanned.changes)?;
    let view = workspace.marker.view.clone();
    let candidates = staged
        .ops
        .iter()
        .filter_map(|op| match op {
            DeltaOp::Upsert {
                object_id,
                size_bytes,
                ..
            } => Some(CandidateObject {
                object_id: *object_id,
                size_bytes: *size_bytes,
            }),
            DeltaOp::Delete { .. } => None,
        })
        .collect::<Vec<_>>();
    let prepared = remote.prepare(
        &view,
        &PrepareRequest {
            base_change_id: workspace.marker.change_id,
            expected_zone_seqs: workspace.marker.frontier.clone(),
            ops: staged.ops.clone(),
            candidate_objects: candidates.clone(),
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
        &ApplyRequest {
            ticket_id: prepared.ticket_id,
            message: message.to_string(),
            ops: staged.ops.clone(),
            uploaded_objects,
            mode: ApplyMode::Main,
        },
    )?;
    advance_store(workspace, &staged.ops, applied.change_id, message)?;
    let mut files = workspace
        .marker
        .files
        .iter()
        .filter(|file| !staged.files.contains_key(&file.path))
        .cloned()
        .collect::<Vec<_>>();
    files.extend(staged.files.into_values().flatten());
    for refreshed in scanned.refreshed {
        if let Some(file) = files.iter_mut().find(|file| file.path == refreshed.path) {
            *file = refreshed;
        }
    }
    workspace.marker.set_files(files);
    workspace.marker.change_id = Some(applied.change_id);
    workspace.marker.save(&workspace.root, &workspace.store)?;
    Ok(PushReport {
        change_id: applied.change_id,
        frontier: workspace.marker.frontier.clone(),
        operations: staged.ops.len(),
        candidate_objects: candidates.len(),
        uploaded_objects: prepared.missing_object_ids,
        round_trips: remote.round_trips(),
    })
}

fn advance_store(
    workspace: &mut Workspace,
    ops: &[DeltaOp],
    change_id: ChangeId,
    message: &str,
) -> anyhow::Result<()> {
    let mut by_zone = BTreeMap::<ZoneId, Vec<DeltaOp>>::new();
    for op in ops {
        by_zone
            .entry(workspace.config.label_for_path(op.path()))
            .or_default()
            .push(op.clone());
    }
    for (zone, ops) in by_zone {
        let expected = workspace.marker.frontier.get(&zone).copied().unwrap_or(0);
        let mut state = workspace.store.zone_state(&zone)?.unwrap_or(ZoneState {
            complete: workspace.config.views().is_full(&workspace.marker.view),
            ..ZoneState::default()
        });
        if state.head_seq != expected {
            continue;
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
            workspace.store.write_zone_state(&zone, &state)?;
            workspace.marker.frontier.insert(zone, expected + 1);
        }
    }
    Ok(())
}
