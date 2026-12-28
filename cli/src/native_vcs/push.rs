use super::{
    checkout::Workspace,
    client::NativeRemote,
    fetch::{FetchStats, ViewContext},
    fsio::{detect_mode, mtime_nanos, read_content},
    marker::CachedFile,
    materialize::refresh,
    paths::workspace_file,
    scan::{ChangeKind, LocalChange, verified_scan},
    store::ZoneState,
};
use crate::error::CliError;
use anyhow::Context;
use scope_api_contract::ErrorCode;
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{
    ApplyRequest, ApplyResponse, ChangeId, CommittedZone, DeltaOp, ObjectId, PathRejection,
    PathRejectionReason, PrepareRequest, UploadedObject, WriteTarget, ZoneDelta, blob_id,
    policy_digest,
};
use serde::{Deserialize, Serialize};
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
    pub recovered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PendingPush {
    author_id: String,
    ticket_id: String,
    message: String,
    staged: Staged,
    pushed_added: bool,
    missing_object_ids: Vec<ObjectId>,
    applied: Option<ApplyResponse>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Staged {
    pub(super) ops: Vec<DeltaOp>,
    zones: BTreeMap<ScopePath, ZoneId>,
    files: BTreeMap<ScopePath, Option<CachedFile>>,
}

pub(super) fn policy_rejection(
    workspace: &Workspace,
    target: WriteTarget,
    change: &LocalChange,
) -> Option<PathRejection> {
    let view = &workspace.marker.view;
    if workspace.labels_authoritative {
        return target
            .authorize_path(
                &workspace.config,
                view,
                &change.path,
                change.content.map(|entry| entry.mode),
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
    target: WriteTarget,
    changes: &[LocalChange],
) -> anyhow::Result<()> {
    let rejections = changes
        .iter()
        .filter_map(|change| policy_rejection(workspace, target, change))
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

fn settle_with_server(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    pending: &PendingPush,
    files: &mut Vec<CachedFile>,
    applied: &ApplyResponse,
) -> anyhow::Result<()> {
    let resuming = !workspace.marker.applying.is_empty();
    if resuming {
        workspace.marker.settle_applying(&workspace.root, "push")?;
        files.clone_from(&workspace.marker.files);
    }
    let other_zones_moved = applied.frontier.iter().any(|(zone, head)| {
        !applied.committed_zones.contains_key(zone)
            && workspace.marker.frontier.get(zone) != Some(head)
    });
    let rebased = resuming
        || other_zones_moved
        || !fast_forwarded(
            workspace,
            &pending.staged,
            &applied.committed_zones,
            &applied.policy_digest,
        )?;
    if !rebased && (labels_exact(workspace) || !pending.pushed_added) {
        advance_store(
            workspace,
            &pending.staged,
            applied.change_id,
            &pending.message,
        )?;
        if workspace.marker.frontier == applied.frontier {
            workspace.marker.change_id = Some(applied.change_id);
            workspace.marker.policy_digest =
                (!applied.policy_digest.is_empty()).then(|| applied.policy_digest.clone());
            workspace.store.record_provenance(
                &applied.frontier,
                Some(applied.change_id),
                workspace.marker.policy_digest.as_deref(),
            )?;
            return Ok(());
        }
    }
    let view = workspace.marker.view.clone();
    let context = ViewContext {
        remote,
        store: &workspace.store,
        views: workspace.config.views(),
        view: &view,
    };
    let mut stats = FetchStats::default();
    let synced = context.sync(&mut stats, &workspace.marker)?;
    let (frontier, entries) = context.snapshot()?;
    if synced.frontier != frontier {
        anyhow::bail!(
            "Another workspace advanced the cache. Retry this push to finish updating the workspace."
        );
    }
    if rebased
        || frontier != applied.frontier
        || synced
            .delta_changes
            .iter()
            .any(|delta_change| *delta_change != applied.change_id)
    {
        context.ensure_objects(&entries, &mut stats)?;
    }
    *files = refresh(&workspace.root, &workspace.store, files, &entries, || {
        let mut marker = workspace.marker.clone();
        marker.files.clone_from(files);
        let mut receipt = pending.clone();
        receipt.applied = Some(applied.clone());
        marker.pending_push = Some(receipt);
        marker
    })?
    .files;
    synced.set_marker(&mut workspace.marker);
    Ok(())
}

fn prepare_push(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    author_id: &str,
    message: &str,
) -> anyhow::Result<PendingPush> {
    let scanned = verified_scan(&workspace.root, &workspace.marker.files, &|path| {
        workspace.added_zone(path)
    })?;
    if scanned.changes.is_empty() {
        return Err(CliError::usage("nothing to push; the workspace is clean").into());
    }
    enforce_policy(workspace, workspace.main_target(), &scanned.changes)?;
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
    workspace.marker.refresh_files(scanned.refreshed);
    Ok(PendingPush {
        author_id: author_id.to_owned(),
        ticket_id: prepared.ticket_id,
        message: message.to_owned(),
        staged,
        pushed_added: scanned
            .changes
            .iter()
            .any(|change| change.status == ChangeKind::Added),
        missing_object_ids: prepared.missing_object_ids,
        applied: None,
    })
}

impl PendingPush {
    fn persist(self, workspace: &mut Workspace) -> anyhow::Result<Self> {
        workspace.marker.pending_push = Some(self);
        workspace.marker.persist(&workspace.root)?;
        workspace
            .marker
            .pending_push
            .take()
            .context("missing pending native push")
    }

    fn request(&self, workspace: &Workspace) -> anyhow::Result<ApplyRequest> {
        let uploaded_objects = self
            .missing_object_ids
            .iter()
            .map(|id| {
                Ok(UploadedObject {
                    object_id: *id,
                    bytes: workspace.store.read_object(id)?,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(ApplyRequest {
            ticket_id: self.ticket_id.clone(),
            message: self.message.clone(),
            ops: self.staged.ops.clone(),
            uploaded_objects,
        })
    }
}

pub(crate) fn push_workspace(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    author_id: &str,
    message: &str,
) -> anyhow::Result<PushReport> {
    let (mut pending, recovered) = match workspace.marker.pending_push.take() {
        Some(pending) => (pending, true),
        None => (
            prepare_push(remote, workspace, author_id, message)?.persist(workspace)?,
            false,
        ),
    };
    if pending.author_id != author_id {
        return Err(
            CliError::conflict("sign in with the account that started this pending push").into(),
        );
    }
    let applied = if let Some(applied) = pending.applied.take() {
        applied
    } else {
        let request = pending.request(workspace)?;
        match remote.apply(&workspace.marker.view, request) {
            Ok(applied) => {
                pending.applied = Some(applied.clone());
                pending = pending.persist(workspace)?;
                applied
            }
            Err(error) => {
                let response = crate::error::response(&error);
                if !recovered
                    && matches!(
                        response.code,
                        ErrorCode::BadRequest
                            | ErrorCode::Conflict
                            | ErrorCode::Forbidden
                            | ErrorCode::Unauthorized
                            | ErrorCode::PayloadTooLarge
                            | ErrorCode::ProtectedPath
                    )
                {
                    workspace.marker.persist(&workspace.root)?;
                    return Err(error);
                }
                return Err(CliError::with_recovery(response, serde_json::json!({
                    "recovery": "Push outcome unknown. Run scope workspace push again with the same account within 24 hours to recover it. If the receipt has expired or access changed, verify the result in repository history before running scope workspace abandon-push --yes and then scope workspace sync.",
                    "pending_push": true,
                })).into());
            }
        }
    };
    let staged = &pending.staged;
    let mut by_path = workspace
        .marker
        .files
        .iter()
        .filter(|file| !staged.files.contains_key(&file.path))
        .map(|file| (file.path.clone(), file.clone()))
        .collect::<BTreeMap<_, _>>();
    for file in staged.files.values().flatten() {
        by_path.insert(file.path.clone(), file.clone());
    }
    let mut files = by_path.into_values().collect::<Vec<_>>();
    settle_with_server(remote, workspace, &pending, &mut files, &applied).map_err(|error| {
        CliError::with_recovery(crate::error::response(&error), serde_json::json!({
            "recovery": "The push committed. Resolve the local error and rerun scope workspace push to finish updating this workspace.",
            "change_id": applied.change_id,
            "frontier": applied.frontier,
        }))
    })?;
    workspace.marker.set_files(files);
    workspace.marker.save(&workspace.root, &workspace.store)?;
    Ok(PushReport {
        change_id: applied.change_id,
        frontier: applied.frontier,
        operations: staged.ops.len(),
        uploaded_objects: pending.missing_object_ids,
        round_trips: remote.round_trips(),
        recovered,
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
            if state.apply(&[delta], true).is_ok() {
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
