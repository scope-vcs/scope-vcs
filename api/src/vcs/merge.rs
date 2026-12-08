use super::{
    access::{NativeRepo, NativeWriter},
    compaction,
    objects::{self, Uploads, ZoneObjects},
    paths::{self, ZoneOps},
    read, rebuild,
    storage::{self, StagedObjects},
    write::{current_frontier, notify_repo_change, random_change_id, unix_now, validate_message},
};
use crate::{error::ApiError, repo_events::RepoChangeReason, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::{
    db::{
        NativeCommit, NativeObjectWrite, NativePathState, NativeSlabWrite, NativeZoneCommit,
        NativeZoneHead,
    },
    error::{PostgresError, PostgresErrorKind},
};
use scope_vcs::{
    ChangeId, CommittedZone, DeltaOp, FileMode, MainHistory, MergeConflict, MergeRequest,
    MergeResponse, ObjectId, VcsError, VersionSide, merge_zone_deltas,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MERGE_ATTEMPTS: usize = 3;

const MAX_MERGE_INPUT_BYTES: u64 = 128 * 1024 * 1024;

const MAX_MERGE_OUTPUT_BYTES: u64 = 128 * 1024 * 1024;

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
        VcsError::OutputLimitExceeded { .. } => too_large("produce", MAX_MERGE_OUTPUT_BYTES),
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

fn too_large(kind: &str, limit: u64) -> ApiError {
    ApiError::payload_too_large(format!(
        "a native merge can {kind} at most {limit} bytes of file contents; merge fewer files"
    ))
}

struct ZonePlan {
    zone: ZoneId,
    head: u64,
    base_seq: u64,
    history: PathHistory,
    ops: Vec<DeltaOp>,
}

struct ZoneMerge {
    head: u64,
    base_seq: u64,
    ops: Vec<DeltaOp>,
    conflicts: Vec<MergeConflict>,
    merged_blobs: BTreeMap<ObjectId, Vec<u8>>,
}

async fn plan_zone(
    state: &AppState,
    repo: &NativeRepo,
    zone: &ZoneId,
    (base_seq, head): (u64, u64),
    ops: &[DeltaOp],
    wanted: &mut BTreeSet<ObjectId>,
) -> Result<ZonePlan, ApiError> {
    let paths = ops.iter().map(|op| op.path().clone()).collect::<Vec<_>>();
    let snapshot = state
        .metadata
        .native_vcs()
        .merge_history(&repo.repo_id, zone, &paths, base_seq, head)
        .await?;
    read::ensure_after_floor(
        zone,
        base_seq,
        &NativeZoneHead {
            history_floor_seq: snapshot.history_floor_seq,
            ..NativeZoneHead::default()
        },
    )?;
    let history = PathHistory {
        current: snapshot.current,
        base: snapshot.base,
    };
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
    Ok(ZonePlan {
        zone: zone.clone(),
        head,
        base_seq,
        history,
        ops: ops.to_vec(),
    })
}

async fn merge_inputs(
    state: &AppState,
    repo: &NativeRepo,
    wanted: BTreeSet<ObjectId>,
    uploads: &Uploads,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let mut blobs = BTreeMap::new();
    let mut stored_ids = Vec::new();
    let mut uploaded_bytes = 0_u64;
    for id in wanted {
        match uploads.get(&id) {
            Some(bytes) => {
                uploaded_bytes = uploaded_bytes.saturating_add(bytes.len() as u64);
                blobs.insert(id, bytes.clone());
            }
            None => stored_ids.push(id),
        }
    }
    let Some(budget) = MAX_MERGE_INPUT_BYTES.checked_sub(uploaded_bytes) else {
        return Err(too_large("read", MAX_MERGE_INPUT_BYTES));
    };
    if !stored_ids.is_empty() {
        blobs.extend(storage::load_objects(state, repo, &stored_ids, budget).await?);
    }
    Ok(blobs)
}

fn merge_plans(
    plans: Vec<ZonePlan>,
    blobs: &BTreeMap<ObjectId, Vec<u8>>,
) -> Result<BTreeMap<ZoneId, ZoneMerge>, ApiError> {
    merge_plans_with_limit(plans, blobs, MAX_MERGE_OUTPUT_BYTES)
}

fn merge_plans_with_limit(
    plans: Vec<ZonePlan>,
    blobs: &BTreeMap<ObjectId, Vec<u8>>,
    max_output_bytes: u64,
) -> Result<BTreeMap<ZoneId, ZoneMerge>, ApiError> {
    let mut remaining_output_bytes = max_output_bytes;
    let mut merges = BTreeMap::new();
    for plan in plans {
        let outcome = merge_zone_deltas(
            plan.base_seq,
            &plan.history,
            &plan.ops,
            remaining_output_bytes,
            |id| blobs.get(id).cloned().ok_or(VcsError::MissingObject(*id)),
        )
        .map_err(merge_error)?;
        let zone_bytes = outcome
            .merged_blobs
            .values()
            .map(|bytes| bytes.len() as u64)
            .fold(0_u64, u64::saturating_add);
        let Some(next_remaining) = remaining_output_bytes.checked_sub(zone_bytes) else {
            return Err(too_large("produce", MAX_MERGE_OUTPUT_BYTES));
        };
        remaining_output_bytes = next_remaining;
        merges.insert(
            plan.zone,
            ZoneMerge {
                head: plan.head,
                base_seq: plan.base_seq,
                ops: outcome.ops,
                conflicts: outcome.conflicts,
                merged_blobs: outcome.merged_blobs,
            },
        );
    }
    Ok(merges)
}

async fn run_merges(
    plans: Vec<ZonePlan>,
    blobs: BTreeMap<ObjectId, Vec<u8>>,
) -> Result<BTreeMap<ZoneId, ZoneMerge>, ApiError> {
    tokio::task::spawn_blocking(move || merge_plans(plans, &blobs))
        .await
        .map_err(|error| ApiError::internal_message(format!("merge task failed: {error}")))?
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
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let published = state
        .metadata
        .native_vcs()
        .published_objects_in(repo_id, &zones, &ids)
        .await?;
    let mut needed = ZoneObjects::new();
    for (zone, merge) in merges {
        for (id, bytes) in &merge.merged_blobs {
            if staged_ids.contains(&(zone.clone(), *id))
                || objects::is_stored(&published, zone, id, bytes.len() as u64)?
            {
                continue;
            }
            needed
                .entry(zone.clone())
                .or_default()
                .insert(*id, bytes.clone());
        }
    }
    Ok(needed)
}

pub(super) enum MergeOutcome {
    Landed(MergeResponse),
    Conflicted(MergeResponse),
}

enum Landing {
    Committed(MergeResponse),
    NotCommitted(MergeOutcome),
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

#[derive(Debug)]
enum SlabCleanup<'a> {
    Keep,
    Discard,
    DiscardUnlessAmbiguous(&'a PostgresError),
}

fn slab_cleanup(result: &Result<Landing, Abort>) -> SlabCleanup<'_> {
    match result {
        Ok(Landing::Committed(_)) => SlabCleanup::Keep,
        Ok(Landing::NotCommitted(_)) | Err(Abort::Api(_)) => SlabCleanup::Discard,
        Err(Abort::Commit(error)) => SlabCleanup::DiscardUnlessAmbiguous(error),
    }
}

fn committed_response(
    mut frontier: BTreeMap<ZoneId, u64>,
    committed_zones: &BTreeMap<ZoneId, CommittedZone>,
    change_id: ChangeId,
    merged_paths: usize,
) -> MergeResponse {
    for (zone, committed) in committed_zones {
        frontier.insert(zone.clone(), committed.zone_seq);
    }
    MergeResponse {
        change_id: Some(change_id),
        frontier,
        merged_paths,
        conflicts: Vec::new(),
    }
}

pub(super) struct MergeInput<'a> {
    pub(super) writer: &'a NativeWriter,
    pub(super) zone_ops: &'a ZoneOps,
    pub(super) uploads: &'a Uploads,
    pub(super) staged: &'a StagedObjects,
    pub(super) base_zone_seqs: &'a BTreeMap<ZoneId, u64>,
    pub(super) message: &'a str,
}

pub(super) async fn merge(
    state: &AppState,
    writer: NativeWriter,
    request: MergeRequest,
) -> Result<MergeOutcome, ApiError> {
    let repo = &writer.repo;
    if request
        .expected_incarnation_id
        .as_ref()
        .is_some_and(|expected| *expected != repo.incarnation_id)
    {
        return Err(ApiError::conflict(
            "repository was recreated; clone again with scope clone --native",
        ));
    }
    validate_message(&request.message)?;
    let zone_ops = paths::zone_ops(&repo.repo_config, &repo.view, &request.request_ops)?;
    rebuild::ensure_current_policy(state, repo).await?;
    let uploads = Uploads::verify(request.uploaded_objects)?;
    let uploaded = objects::verify_possession(state, &repo.repo_id, &zone_ops, &uploads).await?;
    let staged = storage::stage(state, repo.incarnation(), uploaded).await?;
    let input = MergeInput {
        writer: &writer,
        zone_ops: &zone_ops,
        uploads: &uploads,
        staged: &staged,
        base_zone_seqs: &request.base_zone_seqs,
        message: &request.message,
    };
    let result = land(state, &input).await;
    match slab_cleanup(&result) {
        SlabCleanup::Keep => {}
        SlabCleanup::Discard => storage::discard(state, &staged.slabs).await,
        SlabCleanup::DiscardUnlessAmbiguous(error) => {
            storage::discard_unless_ambiguous(state, &staged.slabs, error).await;
        }
    }
    match result {
        Ok(Landing::Committed(response)) => Ok(MergeOutcome::Landed(response)),
        Ok(Landing::NotCommitted(outcome)) => Ok(outcome),
        Err(Abort::Api(error)) => Err(error),
        Err(Abort::Commit(error)) => Err(error.into()),
    }
}

async fn merge_zones(
    state: &AppState,
    input: &MergeInput<'_>,
) -> Result<BTreeMap<ZoneId, ZoneMerge>, ApiError> {
    let repo = &input.writer.repo;
    let touched = input.zone_ops.keys().cloned().collect::<Vec<_>>();
    rebuild::ensure_current_policy(state, repo).await?;
    let heads = state
        .metadata
        .native_vcs()
        .zone_heads(&repo.repo_id, &touched)
        .await?;
    let mut plans = Vec::with_capacity(input.zone_ops.len());
    let mut wanted = BTreeSet::new();
    for (zone, ops) in input.zone_ops {
        let current = heads.get(zone).cloned().unwrap_or_default();
        let head = current.head_seq;
        let base_seq = input.base_zone_seqs.get(zone).copied().unwrap_or(0);
        if base_seq > head {
            return Err(ApiError::bad_request(format!(
                "base sequence {base_seq} for zone {zone} is ahead of main"
            )));
        }
        read::ensure_after_floor(zone, base_seq, &current)?;
        plans.push(plan_zone(state, repo, zone, (base_seq, head), ops, &mut wanted).await?);
    }
    let blobs = merge_inputs(state, repo, wanted, input.uploads).await?;
    run_merges(plans, blobs).await
}

pub(super) enum Planned {
    Conflicted(Vec<MergeConflict>),
    Unchanged,
    Ready(Box<ReadyCommit>),
}

pub(super) struct ReadyCommit {
    pub(super) commit: NativeCommit,
    pub(super) merged_slabs: Vec<NativeSlabWrite>,
    pub(super) merged_paths: usize,
}

pub(super) fn native_commit(
    input: &MergeInput<'_>,
    zones: Vec<NativeZoneCommit>,
    (slabs, objects): (Vec<NativeSlabWrite>, Vec<NativeObjectWrite>),
) -> Result<NativeCommit, ApiError> {
    let repo = &input.writer.repo;
    Ok(NativeCommit {
        repo_id: repo.repo_id.clone(),
        incarnation_id: repo.incarnation_id.clone(),
        repo_config: repo.repo_config.clone(),
        change_id: random_change_id()?,
        author_id: input.writer.author_id.clone(),
        message: input.message.to_string(),
        occurred_at_unix: unix_now()?,
        policy_digest: repo.policy_digest.clone(),
        zones,
        slabs: [&input.staged.slabs[..], &slabs[..]].concat(),
        objects: [&input.staged.objects[..], &objects[..]].concat(),
        consume_ticket: None,
    })
}

pub(super) async fn plan_commit(
    state: &AppState,
    input: &MergeInput<'_>,
) -> Result<Planned, ApiError> {
    let repo = &input.writer.repo;
    let merges = merge_zones(state, input).await?;
    let conflicts = merges
        .values()
        .flat_map(|merge| merge.conflicts.iter().cloned())
        .collect::<Vec<_>>();
    if !conflicts.is_empty() {
        return Ok(Planned::Conflicted(conflicts));
    }
    let merged_paths = merges.values().map(|merge| merge.ops.len()).sum::<usize>();
    if merged_paths == 0 {
        return Ok(Planned::Unchanged);
    }
    let needed = merged_objects(state, &repo.repo_id, &merges, input.staged).await?;
    let merged = storage::stage(state, repo.incarnation(), needed).await?;
    let zones = merges
        .into_iter()
        .filter(|(_, merge)| !merge.ops.is_empty())
        .map(|(zone, merge)| NativeZoneCommit {
            zone,
            expected_head: merge.head,
            history_base_seq: Some(merge.base_seq),
            ops: merge.ops,
        })
        .collect();
    let merged_slabs = merged.slabs.clone();
    match native_commit(input, zones, (merged.slabs, merged.objects)) {
        Ok(commit) => Ok(Planned::Ready(Box::new(ReadyCommit {
            commit,
            merged_slabs,
            merged_paths,
        }))),
        Err(error) => {
            storage::discard(state, &merged_slabs).await;
            Err(error)
        }
    }
}

pub(super) fn retries(error: &PostgresError, attempt: usize) -> bool {
    error.kind == PostgresErrorKind::Conflict && attempt < MERGE_ATTEMPTS
}

async fn not_committed(
    state: &AppState,
    repo: &NativeRepo,
    conflicts: Vec<MergeConflict>,
) -> Result<Landing, Abort> {
    let response = MergeResponse {
        change_id: None,
        frontier: current_frontier(state, repo).await?,
        merged_paths: 0,
        conflicts,
    };
    Ok(Landing::NotCommitted(if response.conflicts.is_empty() {
        MergeOutcome::Landed(response)
    } else {
        MergeOutcome::Conflicted(response)
    }))
}

async fn land(state: &AppState, input: &MergeInput<'_>) -> Result<Landing, Abort> {
    let repo = &input.writer.repo;
    for attempt in 1..=MERGE_ATTEMPTS {
        let ready = match plan_commit(state, input).await? {
            Planned::Ready(ready) => ready,
            Planned::Conflicted(conflicts) => return not_committed(state, repo, conflicts).await,
            Planned::Unchanged => return not_committed(state, repo, Vec::new()).await,
        };
        let ReadyCommit {
            commit,
            merged_slabs,
            merged_paths,
        } = *ready;
        let change_id = commit.change_id;
        let frontier = current_frontier(state, repo).await?;
        match state.metadata.native_vcs().commit(commit).await {
            Ok(committed_zones) => {
                notify_repo_change(state, repo, RepoChangeReason::PushReceived).await;
                compaction::schedule(state, repo, &committed_zones);
                return Ok(Landing::Committed(committed_response(
                    frontier,
                    &committed_zones,
                    change_id,
                    merged_paths,
                )));
            }
            Err(error) => {
                storage::discard_unless_ambiguous(state, &merged_slabs, &error).await;
                if !retries(&error, attempt) {
                    return Err(Abort::Commit(error));
                }
                tracing::debug!(%error, attempt, "native merge raced another push; retrying");
            }
        }
    }
    Err(ApiError::conflict("main kept moving during the merge; retry").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> ZoneId {
        ZoneId::parse(name).unwrap()
    }

    fn postgres(kind: PostgresErrorKind) -> PostgresError {
        PostgresError {
            kind,
            message: "commit failed".into(),
        }
    }

    #[test]
    fn committed_merges_keep_their_slabs() {
        let change_id = ChangeId::random().unwrap();
        let committed = BTreeMap::from([(
            zone("public"),
            CommittedZone {
                parent_seq: 3,
                zone_seq: 4,
            },
        )]);
        let frontier = BTreeMap::from([(zone("public"), 3), (zone("private"), 9)]);
        let response = committed_response(frontier, &committed, change_id, 2);
        assert_eq!(
            response.frontier,
            BTreeMap::from([(zone("public"), 4), (zone("private"), 9)])
        );
        let landed = Ok(Landing::Committed(response));
        assert!(matches!(slab_cleanup(&landed), SlabCleanup::Keep));
    }

    #[test]
    fn uncommitted_merges_discard_slabs_unless_the_commit_is_ambiguous() {
        let unchanged = Ok(Landing::NotCommitted(MergeOutcome::Landed(MergeResponse {
            change_id: None,
            frontier: BTreeMap::new(),
            merged_paths: 0,
            conflicts: Vec::new(),
        })));
        assert!(matches!(slab_cleanup(&unchanged), SlabCleanup::Discard));
        let refused = Err(Abort::Api(ApiError::bad_request("bad merge")));
        assert!(matches!(slab_cleanup(&refused), SlabCleanup::Discard));
        for kind in [PostgresErrorKind::Internal, PostgresErrorKind::Conflict] {
            let failed = Err(Abort::Commit(postgres(kind)));
            assert!(matches!(
                slab_cleanup(&failed),
                SlabCleanup::DiscardUnlessAmbiguous(error) if error.kind == kind
            ));
        }
    }

    #[test]
    fn merge_plans_enforce_output_budget_across_zones() {
        use crate::error::ErrorKind;
        use scope_vcs::{ZoneEntry, blob_id};

        let base: &[u8] = b"one\ntwo\nthree\nfour\nfive\n";
        let main: &[u8] = b"ONE\ntwo\nthree\nfour\nfive\n";
        let req_a: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_A\n";
        let req_b: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_B\n";
        let blobs = BTreeMap::from([
            (blob_id(base), base.to_vec()),
            (blob_id(main), main.to_vec()),
            (blob_id(req_a), req_a.to_vec()),
            (blob_id(req_b), req_b.to_vec()),
        ]);
        let make_plan = |zone_name: &str, raw_path: &str, req: &[u8]| {
            let path = ScopePath::parse(raw_path).unwrap();
            let entry = |bytes: &[u8]| ZoneEntry {
                path: path.clone(),
                mode: FileMode::Regular,
                object_id: blob_id(bytes),
                size_bytes: bytes.len() as u64,
            };
            ZonePlan {
                zone: zone(zone_name),
                head: 2,
                base_seq: 1,
                history: PathHistory {
                    current: BTreeMap::from([(
                        path.clone(),
                        NativePathState {
                            last_seq: 2,
                            entry: Some(entry(main)),
                        },
                    )]),
                    base: BTreeMap::from([(
                        path.clone(),
                        NativePathState {
                            last_seq: 1,
                            entry: Some(entry(base)),
                        },
                    )]),
                },
                ops: vec![DeltaOp::Upsert {
                    path,
                    mode: FileMode::Regular,
                    object_id: blob_id(req),
                    size_bytes: req.len() as u64,
                }],
            }
        };
        let one_merged_len = b"ONE\ntwo\nthree\nfour\nFIVE_A\n".len() as u64;
        let plans = vec![
            make_plan("public", "/a.txt", req_a),
            make_plan("private", "/b.txt", req_b),
        ];
        let error = match merge_plans_with_limit(plans, &blobs, one_merged_len) {
            Ok(_) => panic!("expected payload too large"),
            Err(error) => error,
        };
        assert_eq!(error.kind, ErrorKind::PayloadTooLarge);
    }
}
