use super::{
    access::{NativeRepo, NativeWriter},
    objects::{self, Uploads, ZoneObjects},
    paths::{self, ZoneOps},
    storage,
    write::{current_frontier, random_change_id, unix_now, validate_message},
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::{
    db::{NativeCommit, NativePathState, NativeZoneCommit},
    error::PostgresErrorKind,
};
use scope_vcs::{
    ConflictEntry, DeltaOp, FileMode, MainHistory, MergeRequest, MergeResponse, ObjectId,
    RequestScope, VcsError, VersionSide, merge_zone_deltas,
};
use std::collections::{BTreeMap, BTreeSet};

const MERGE_ATTEMPTS: usize = 3;

struct PathHistory {
    states: BTreeMap<ScopePath, NativePathState>,
    base: BTreeMap<ScopePath, Option<VersionSide>>,
}

impl MainHistory for PathHistory {
    fn last_modified(&self, path: &ScopePath) -> Option<u64> {
        self.states.get(path).map(|state| state.last_seq)
    }

    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.base.get(path).copied().flatten()
    }

    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.states
            .get(path)
            .and_then(|state| state.entry.as_ref())
            .map(VersionSide::from)
    }
}

fn theirs(op: &DeltaOp) -> Option<VersionSide> {
    match op {
        DeltaOp::Upsert {
            mode,
            object_id,
            size_bytes,
            ..
        } => Some(VersionSide {
            mode: *mode,
            object_id: *object_id,
            size_bytes: *size_bytes,
        }),
        DeltaOp::Delete { .. } => None,
    }
}

fn needs_content_merge(sides: [Option<VersionSide>; 3]) -> Option<[ObjectId; 3]> {
    let [Some(base), Some(ours), Some(theirs)] = sides else {
        return None;
    };
    let ids = [base.object_id, ours.object_id, theirs.object_id];
    let distinct = ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2];
    let symlink = [base.mode, ours.mode, theirs.mode].contains(&FileMode::Symlink);
    (distinct && !symlink).then_some(ids)
}

fn merge_error(error: VcsError) -> ApiError {
    match error {
        VcsError::MissingObject(_) | VcsError::Integrity(_) => {
            ApiError::internal_message(format!("native merge failed: {error}"))
        }
        VcsError::Malformed(_)
        | VcsError::Authentication(_)
        | VcsError::UnsupportedVersion(_)
        | VcsError::Compression(_)
        | VcsError::Randomness
        | VcsError::InvalidDelta(_)
        | VcsError::OverlappingPath(_)
        | VcsError::UnknownView(_)
        | VcsError::InvalidTransfer(_)
        | VcsError::RequestRejected(_)
        | VcsError::UnresolvedConflicts(_) => ApiError::bad_request(error),
    }
}

struct ZoneMerge {
    head: u64,
    ops: Vec<DeltaOp>,
    conflicts: Vec<ConflictEntry>,
    merged_blobs: BTreeMap<ObjectId, Vec<u8>>,
}

async fn merge_zone(
    state: &AppState,
    repo: &NativeRepo,
    zone: &ZoneId,
    base_seq: u64,
    head: u64,
    ops: &[DeltaOp],
    uploads: &Uploads,
) -> Result<ZoneMerge, ApiError> {
    let store = state.metadata.native_vcs();
    let paths = ops.iter().map(|op| op.path().clone()).collect::<Vec<_>>();
    let states = store.path_states(&repo.repo_id, zone, &paths).await?;
    let mut history = PathHistory {
        states,
        base: BTreeMap::new(),
    };
    let mut wanted = BTreeSet::new();
    for op in ops {
        let path = op.path();
        if history
            .last_modified(path)
            .is_none_or(|modified| modified <= base_seq)
        {
            continue;
        }
        let base = store
            .path_version_at(&repo.repo_id, zone, path, base_seq)
            .await?
            .as_ref()
            .map(VersionSide::from);
        history.base.insert(path.clone(), base);
        if let Some(ids) = needs_content_merge([base, history.head_entry(path), theirs(op)]) {
            wanted.extend(ids);
        }
    }
    let mut blobs = BTreeMap::new();
    let stored_ids = wanted
        .iter()
        .filter(|id| match uploads.get(id) {
            Some(bytes) => {
                blobs.insert(**id, bytes.clone());
                false
            }
            None => true,
        })
        .copied()
        .collect::<Vec<_>>();
    blobs.extend(storage::load_published(state, &repo.repo_id, zone, &stored_ids).await?);
    let scope = RequestScope {
        repo_config: &repo.repo_config,
        view: &repo.view,
        zone,
    };
    let outcome = merge_zone_deltas(&scope, base_seq, &history, ops, |id| {
        blobs.get(id).cloned().ok_or(VcsError::MissingObject(*id))
    })
    .map_err(merge_error)?;
    Ok(ZoneMerge {
        head,
        ops: outcome.ops,
        conflicts: outcome.conflicts,
        merged_blobs: outcome
            .merged_blobs
            .into_iter()
            .map(|blob| (blob.object_id, blob.bytes))
            .collect(),
    })
}

fn objects_for(merges: &BTreeMap<ZoneId, ZoneMerge>, uploaded: &ZoneObjects) -> ZoneObjects {
    let mut needed = ZoneObjects::new();
    for (zone, merge) in merges {
        for op in &merge.ops {
            let DeltaOp::Upsert { object_id, .. } = op else {
                continue;
            };
            let bytes = uploaded
                .get(zone)
                .and_then(|objects| objects.get(object_id))
                .or_else(|| merge.merged_blobs.get(object_id));
            if let Some(bytes) = bytes {
                needed
                    .entry(zone.clone())
                    .or_default()
                    .insert(*object_id, bytes.clone());
            }
        }
    }
    needed
}

pub(super) enum MergeOutcome {
    Landed(MergeResponse),
    Conflicted(MergeResponse),
}

pub(super) async fn merge(
    state: &AppState,
    writer: NativeWriter,
    request: MergeRequest,
) -> Result<MergeOutcome, ApiError> {
    let repo = &writer.repo;
    validate_message(&request.message)?;
    let zone_ops: ZoneOps = paths::zone_ops(&repo.repo_config, &repo.view, &request.request_ops)?;
    let uploads = Uploads::verify(request.uploaded_objects)?;
    let uploaded = objects::verify_possession(state, &repo.repo_id, &zone_ops, &uploads).await?;
    let touched = zone_ops.keys().cloned().collect::<Vec<_>>();
    for attempt in 1..=MERGE_ATTEMPTS {
        let frontiers = state
            .metadata
            .native_vcs()
            .zone_frontiers(&repo.repo_id, &touched)
            .await?;
        let mut merges = BTreeMap::new();
        for (zone, ops) in &zone_ops {
            let head = frontiers.get(zone).map_or(0, |frontier| frontier.head_seq);
            let base_seq = request.base_zone_seqs.get(zone).copied().unwrap_or(0);
            if base_seq > head {
                return Err(ApiError::bad_request(format!(
                    "base sequence {base_seq} for zone {zone} is ahead of main"
                )));
            }
            let merged = merge_zone(state, repo, zone, base_seq, head, ops, &uploads).await?;
            merges.insert(zone.clone(), merged);
        }
        let conflicts = merges
            .values()
            .flat_map(|merge| merge.conflicts.iter().cloned())
            .collect::<Vec<_>>();
        if !conflicts.is_empty() && !request.allow_conflicts {
            return Ok(MergeOutcome::Conflicted(MergeResponse {
                change_id: None,
                frontier: current_frontier(state, repo).await?,
                merged_paths: 0,
                conflicts,
            }));
        }
        let merged_paths = merges.values().map(|merge| merge.ops.len()).sum::<usize>();
        if merged_paths == 0 {
            return Ok(MergeOutcome::Landed(MergeResponse {
                change_id: None,
                frontier: current_frontier(state, repo).await?,
                merged_paths,
                conflicts,
            }));
        }
        let next_seqs = merges
            .iter()
            .filter(|(_, merge)| !merge.ops.is_empty())
            .map(|(zone, merge)| (zone.clone(), merge.head + 1))
            .collect();
        let change_id = random_change_id()?;
        let occurred_at_unix = unix_now()?;
        let staged = storage::stage(
            state,
            &repo.repo_id,
            objects_for(&merges, &uploaded),
            &next_seqs,
        )
        .await?;
        let slabs = staged.slabs.clone();
        let zones = merges
            .into_iter()
            .filter(|(_, merge)| !merge.ops.is_empty())
            .map(|(zone, merge)| NativeZoneCommit {
                zone,
                expected_head: merge.head,
                ops: merge.ops,
            })
            .collect();
        let committed = state
            .metadata
            .native_vcs()
            .commit(NativeCommit {
                repo_id: repo.repo_id.clone(),
                change_id,
                parent_change_id: request.base_change_id,
                author_id: writer.author_id.clone(),
                message: request.message.clone(),
                occurred_at_unix,
                zones,
                slabs: staged.slabs,
                objects: staged.objects,
                consume_ticket: None,
            })
            .await;
        if let Err(error) = &committed {
            storage::discard_unless_ambiguous(state, &slabs, error).await;
        }
        match committed {
            Ok(_) => {
                return Ok(MergeOutcome::Landed(MergeResponse {
                    change_id: Some(change_id),
                    frontier: current_frontier(state, repo).await?,
                    merged_paths,
                    conflicts,
                }));
            }
            Err(error) if error.kind == PostgresErrorKind::Conflict && attempt < MERGE_ATTEMPTS => {
                tracing::debug!(%error, attempt, "native merge raced another push; retrying");
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(ApiError::conflict(
        "main kept moving during the merge; retry",
    ))
}
