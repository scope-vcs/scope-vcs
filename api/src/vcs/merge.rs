use super::{
    access::{NativeRepo, NativeWriter},
    compaction,
    objects::{self, Uploads, ZoneObjects},
    paths::{self, ZoneOps},
    storage::{self, StagedObjects},
    write::{current_frontier, random_change_id, unix_now, validate_message},
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::{
    db::{NativeCommit, NativePathState, NativeZoneCommit},
    error::{PostgresError, PostgresErrorKind},
};
use scope_vcs::{
    ChangeId, DeltaOp, FileMode, MainHistory, MergeConflict, MergeRequest, MergeResponse, ObjectId,
    VcsError, VersionSide, merge_zone_deltas,
};
use std::collections::{BTreeMap, BTreeSet};

const MERGE_ATTEMPTS: usize = 3;

const MAX_MERGE_INPUT_BYTES: u64 = 128 * 1024 * 1024;

struct PathHistory {
    current: BTreeMap<ScopePath, NativePathState>,
    base: BTreeMap<ScopePath, NativePathState>,
}

impl MainHistory for PathHistory {
    fn last_modified(&self, path: &ScopePath) -> Option<u64> {
        self.current.get(path).map(|state| state.last_seq)
    }

    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.base
            .get(path)
            .and_then(|state| state.entry.as_ref())
            .map(VersionSide::from)
    }

    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.current
            .get(path)
            .and_then(|state| state.entry.as_ref())
            .map(VersionSide::from)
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
        | VcsError::UnknownView(_) => ApiError::bad_request(error),
    }
}

struct ZoneMerge {
    head: u64,
    ops: Vec<DeltaOp>,
    conflicts: Vec<MergeConflict>,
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
    let current = store
        .path_versions_at(&repo.repo_id, zone, &paths, head)
        .await?;
    let moved = paths
        .into_iter()
        .filter(|path| {
            current
                .get(path)
                .is_some_and(|state| state.last_seq > base_seq)
        })
        .collect::<Vec<_>>();
    let base = if moved.is_empty() {
        BTreeMap::new()
    } else {
        store
            .path_versions_at(&repo.repo_id, zone, &moved, base_seq)
            .await?
    };
    let history = PathHistory { current, base };
    let mut wanted = BTreeSet::new();
    for op in ops {
        let path = op.path();
        if history
            .last_modified(path)
            .is_none_or(|modified| modified <= base_seq)
        {
            continue;
        }
        let sides = [
            history.base_entry(path),
            history.head_entry(path),
            VersionSide::of_op(op),
        ];
        if let Some(ids) = needs_content_merge(sides) {
            wanted.extend(ids);
        }
    }
    let mut blobs = BTreeMap::new();
    let mut stored_ids = Vec::new();
    for id in wanted {
        match uploads.get(&id) {
            Some(bytes) => {
                blobs.insert(id, bytes.clone());
            }
            None => stored_ids.push(id),
        }
    }
    if !stored_ids.is_empty() {
        blobs.extend(
            storage::load_objects(
                state,
                &repo.repo_id,
                std::slice::from_ref(zone),
                &stored_ids,
                MAX_MERGE_INPUT_BYTES,
            )
            .await?,
        );
    }
    let outcome = merge_zone_deltas(base_seq, &history, ops, |id| {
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

async fn merged_objects(
    state: &AppState,
    repo_id: &str,
    merges: &BTreeMap<ZoneId, ZoneMerge>,
    staged: &StagedObjects,
) -> Result<ZoneObjects, ApiError> {
    let staged_ids = staged
        .objects
        .iter()
        .map(|object| (object.zone.clone(), object.object_id))
        .collect::<BTreeSet<_>>();
    let zones = merges.keys().cloned().collect::<Vec<_>>();
    let ids = merges
        .values()
        .flat_map(|merge| merge.merged_blobs.keys().copied())
        .collect::<Vec<_>>();
    let published = state
        .metadata
        .native_vcs()
        .published_objects_in(repo_id, &zones, &ids)
        .await?;
    let mut needed = ZoneObjects::new();
    for (zone, merge) in merges {
        for (id, bytes) in &merge.merged_blobs {
            let key = (zone.clone(), *id);
            if !staged_ids.contains(&key) && !published.contains(&key) {
                needed
                    .entry(zone.clone())
                    .or_default()
                    .insert(*id, bytes.clone());
            }
        }
    }
    Ok(needed)
}

pub(super) enum MergeOutcome {
    Landed(MergeResponse),
    Conflicted(MergeResponse),
}

enum Abort {
    Api(ApiError),
    Commit(PostgresError),
}

impl From<ApiError> for Abort {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<PostgresError> for Abort {
    fn from(error: PostgresError) -> Self {
        Self::Api(error.into())
    }
}

struct MergeInput<'a> {
    writer: &'a NativeWriter,
    zone_ops: &'a ZoneOps,
    uploads: &'a Uploads,
    staged: &'a StagedObjects,
    base_change_id: Option<ChangeId>,
    base_zone_seqs: &'a BTreeMap<ZoneId, u64>,
    message: &'a str,
}

pub(super) async fn merge(
    state: &AppState,
    writer: NativeWriter,
    request: MergeRequest,
) -> Result<MergeOutcome, ApiError> {
    let repo = &writer.repo;
    validate_message(&request.message)?;
    let zone_ops = paths::zone_ops(&repo.repo_config, &repo.view, &request.request_ops)?;
    let uploads = Uploads::verify(request.uploaded_objects)?;
    let uploaded = objects::verify_possession(state, &repo.repo_id, &zone_ops, &uploads).await?;
    let staged = storage::stage(state, &repo.repo_id, uploaded).await?;
    let input = MergeInput {
        writer: &writer,
        zone_ops: &zone_ops,
        uploads: &uploads,
        staged: &staged,
        base_change_id: request.base_change_id,
        base_zone_seqs: &request.base_zone_seqs,
        message: &request.message,
    };
    match land(state, &input).await {
        Ok(MergeOutcome::Landed(response)) if response.change_id.is_some() => {
            Ok(MergeOutcome::Landed(response))
        }
        Ok(outcome) => {
            storage::discard(state, &staged.slabs).await;
            Ok(outcome)
        }
        Err(Abort::Api(error)) => {
            storage::discard(state, &staged.slabs).await;
            Err(error)
        }
        Err(Abort::Commit(error)) => {
            storage::discard_unless_ambiguous(state, &staged.slabs, &error).await;
            Err(error.into())
        }
    }
}

async fn land(state: &AppState, input: &MergeInput<'_>) -> Result<MergeOutcome, Abort> {
    let repo = &input.writer.repo;
    let touched = input.zone_ops.keys().cloned().collect::<Vec<_>>();
    for attempt in 1..=MERGE_ATTEMPTS {
        let heads = state
            .metadata
            .native_vcs()
            .zone_heads(&repo.repo_id, &touched)
            .await?;
        let mut merges = BTreeMap::new();
        for (zone, ops) in input.zone_ops {
            let head = heads.get(zone).map_or(0, |head| head.head_seq);
            let base_seq = input.base_zone_seqs.get(zone).copied().unwrap_or(0);
            if base_seq > head {
                return Err(ApiError::bad_request(format!(
                    "base sequence {base_seq} for zone {zone} is ahead of main"
                ))
                .into());
            }
            let merged = merge_zone(state, repo, zone, base_seq, head, ops, input.uploads).await?;
            merges.insert(zone.clone(), merged);
        }
        let conflicts = merges
            .values()
            .flat_map(|merge| merge.conflicts.iter().cloned())
            .collect::<Vec<_>>();
        let merged_paths = merges.values().map(|merge| merge.ops.len()).sum::<usize>();
        if !conflicts.is_empty() || merged_paths == 0 {
            let response = MergeResponse {
                change_id: None,
                frontier: current_frontier(state, repo).await?,
                merged_paths: 0,
                conflicts,
            };
            return Ok(if response.conflicts.is_empty() {
                MergeOutcome::Landed(response)
            } else {
                MergeOutcome::Conflicted(response)
            });
        }
        let needed = merged_objects(state, &repo.repo_id, &merges, input.staged).await?;
        let merged = storage::stage(state, &repo.repo_id, needed).await?;
        let change_id = random_change_id()?;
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
                parent_change_id: input.base_change_id,
                author_id: input.writer.author_id.clone(),
                message: input.message.to_string(),
                occurred_at_unix: unix_now()?,
                policy_digest: repo.policy_digest.clone(),
                zones,
                slabs: [&input.staged.slabs[..], &merged.slabs[..]].concat(),
                objects: [&input.staged.objects[..], &merged.objects[..]].concat(),
                consume_ticket: None,
            })
            .await;
        match committed {
            Ok(heads) => {
                compaction::schedule(state, &repo.repo_id, &heads);
                return Ok(MergeOutcome::Landed(MergeResponse {
                    change_id: Some(change_id),
                    frontier: current_frontier(state, repo).await?,
                    merged_paths,
                    conflicts: Vec::new(),
                }));
            }
            Err(error) => {
                storage::discard_unless_ambiguous(state, &merged.slabs, &error).await;
                if error.kind != PostgresErrorKind::Conflict || attempt == MERGE_ATTEMPTS {
                    return Err(Abort::Commit(error));
                }
                tracing::debug!(%error, attempt, "native merge raced another push; retrying");
            }
        }
    }
    Err(ApiError::conflict("main kept moving during the merge; retry").into())
}
