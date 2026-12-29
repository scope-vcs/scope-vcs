use super::{access::NativeRepo, storage};
use crate::{error::ApiError, state::AppState};
use scope_domain::{
    policy::ScopePath,
    requests::{FileDiffStat, FileLineChanges, RevisionDiffStat, RevisionDiffStatBuilder},
    views::ZoneId,
};
use scope_postgres::db::{
    NativePathAt, NativePathState, NativeRequestRevision, NativeZoneHead, NativeZoneOps,
};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry, line_changes};
use std::collections::{BTreeMap, BTreeSet};

const MAX_COUNTED_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub(super) const MAX_COUNTED_BYTES: u64 = 64 * 1024 * 1024;

pub(super) type BaseSeqs = BTreeMap<ZoneId, u64>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RevisionChange {
    pub(super) zone: ZoneId,
    pub(super) path: ScopePath,
    pub(super) old: Option<ZoneEntry>,
    pub(super) new: Option<ZoneEntry>,
}

pub(super) struct RevisionSide<'a> {
    pub(super) base: &'a BaseSeqs,
    pub(super) overlay: Option<&'a NativeZoneOps>,
    pub(super) ops: Option<&'a NativeZoneOps>,
}

impl<'a> RevisionSide<'a> {
    pub(super) fn base_of(revision: &'a NativeRequestRevision) -> Self {
        Self {
            base: &revision.base_zone_seqs,
            overlay: Some(&revision.base_ops),
            ops: None,
        }
    }

    pub(super) fn head_of(revision: &'a NativeRequestRevision) -> Self {
        Self {
            ops: Some(&revision.zone_ops),
            ..Self::base_of(revision)
        }
    }

    fn ops_on(&self, zone: &ZoneId) -> BTreeMap<&'a ScopePath, &'a DeltaOp> {
        let layers = [self.ops, self.overlay].into_iter().flatten();
        let mut first = BTreeMap::new();
        for op in layers.filter_map(|ops| ops.get(zone)).flatten() {
            first.entry(op.path()).or_insert(op);
        }
        first
    }
}

pub(super) fn applied(op: &DeltaOp) -> Option<ZoneEntry> {
    match op {
        DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        } => Some(ZoneEntry {
            path: path.clone(),
            mode: *mode,
            object_id: *object_id,
            size_bytes: *size_bytes,
        }),
        DeltaOp::Delete { .. } => None,
    }
}

pub(super) type TouchedPaths = BTreeMap<ZoneId, BTreeSet<ScopePath>>;

pub(super) fn touched(ops: &[&NativeZoneOps]) -> TouchedPaths {
    let mut touched = TouchedPaths::new();
    for (zone, ops) in ops.iter().flat_map(|ops| ops.iter()) {
        touched
            .entry(zone.clone())
            .or_default()
            .extend(ops.iter().map(|op| op.path().clone()));
    }
    touched
}

pub(super) fn ensure_base_retained(
    zone: &ZoneId,
    seq: u64,
    head: &NativeZoneHead,
) -> Result<(), ApiError> {
    let floor = head.history_floor_seq;
    if floor > 0 && seq <= floor {
        return Err(ApiError::conflict(format!(
            "zone {zone} history this request is based on was pruned; push a new revision"
        )));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct StoredBases {
    heads: BTreeMap<ZoneId, NativeZoneHead>,
    paths: BTreeMap<NativePathAt, Option<NativePathState>>,
}

impl StoredBases {
    pub(super) async fn read(
        state: &AppState,
        repo_id: &str,
        mut zones: BTreeSet<ZoneId>,
        wanted: BTreeSet<NativePathAt>,
    ) -> Result<Self, ApiError> {
        zones.extend(wanted.iter().map(|(zone, ..)| zone.clone()));
        if zones.is_empty() {
            return Ok(Self::default());
        }
        let store = state.metadata.native_vcs();
        let wanted = wanted.into_iter().collect::<Vec<_>>();
        let zones = Vec::from_iter(zones);
        let mut found = store.paths_at(repo_id, &wanted).await?;
        let heads = store.zone_heads(repo_id, &zones).await?;
        let paths = wanted
            .into_iter()
            .map(|at| {
                let state = found.remove(&at);
                (at, state)
            })
            .collect();
        Ok(Self { heads, paths })
    }

    async fn zone_heads(
        &self,
        state: &AppState,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneHead>, ApiError> {
        let known = |zone: &ZoneId| Some((zone.clone(), self.heads.get(zone)?.clone()));
        if let Some(heads) = zones.iter().map(known).collect() {
            return Ok(heads);
        }
        Ok(state
            .metadata
            .native_vcs()
            .zone_heads(repo_id, zones)
            .await?)
    }

    async fn path_versions_at(
        &self,
        state: &AppState,
        repo_id: &str,
        (zone, seq): (&ZoneId, u64),
        paths: &[ScopePath],
    ) -> Result<BTreeMap<ScopePath, NativePathState>, ApiError> {
        let known = |path: &ScopePath| {
            let state = self.paths.get(&(zone.clone(), seq, path.clone()))?;
            Some((path.clone(), state.clone()))
        };
        if let Some(states) = paths.iter().map(known).collect::<Option<Vec<_>>>() {
            return Ok(states
                .into_iter()
                .filter_map(|(path, state)| Some((path, state?)))
                .collect());
        }
        Ok(state
            .metadata
            .native_vcs()
            .path_versions_at(repo_id, zone, paths, seq)
            .await?)
    }
}

async fn resolve(
    state: &AppState,
    repo_id: &str,
    bases: &StoredBases,
    side: &RevisionSide<'_>,
    (touched, wanted): (&TouchedPaths, &TouchedPaths),
) -> Result<BTreeMap<(ZoneId, ScopePath), Option<ZoneEntry>>, ApiError> {
    let based = touched
        .keys()
        .filter(|zone| side.base.get(*zone).is_some_and(|seq| *seq > 0))
        .cloned()
        .collect::<Vec<_>>();
    let heads = if based.is_empty() {
        BTreeMap::new()
    } else {
        bases.zone_heads(state, repo_id, &based).await?
    };
    let mut resolved = BTreeMap::new();
    for (zone, touched) in touched {
        let ops = side.ops_on(zone);
        let seq = side.base.get(zone).copied().unwrap_or(0);
        if seq > 0
            && let Some(head) = heads.get(zone)
            && touched.iter().any(|path| !ops.contains_key(path))
        {
            ensure_base_retained(zone, seq, head)?;
        }
        let mut from_base = Vec::new();
        for path in wanted.get(zone).into_iter().flatten() {
            match ops.get(path) {
                Some(op) => {
                    resolved.insert((zone.clone(), path.clone()), applied(op));
                }
                None => from_base.push(path.clone()),
            }
        }
        let mut stored = if seq == 0 || from_base.is_empty() {
            BTreeMap::new()
        } else {
            bases
                .path_versions_at(state, repo_id, (zone, seq), &from_base)
                .await?
        };
        for path in from_base {
            let entry = stored.remove(&path).and_then(|state| state.entry);
            resolved.insert((zone.clone(), path), entry);
        }
    }
    Ok(resolved)
}

pub(super) async fn changes(
    state: &AppState,
    repo_id: &str,
    sides: (RevisionSide<'_>, RevisionSide<'_>),
    touched: &TouchedPaths,
) -> Result<Vec<RevisionChange>, ApiError> {
    let bases = StoredBases::default();
    changes_from(state, repo_id, &bases, sides, (touched, touched)).await
}

pub(super) async fn changes_from(
    state: &AppState,
    repo_id: &str,
    bases: &StoredBases,
    (old, new): (RevisionSide<'_>, RevisionSide<'_>),
    paths: (&TouchedPaths, &TouchedPaths),
) -> Result<Vec<RevisionChange>, ApiError> {
    let mut before = resolve(state, repo_id, bases, &old, paths).await?;
    let after = resolve(state, repo_id, bases, &new, paths).await?;
    Ok(after
        .into_iter()
        .filter_map(|((zone, path), new)| {
            let old = before.remove(&(zone.clone(), path.clone())).flatten();
            (old != new).then_some(RevisionChange {
                zone,
                path,
                old,
                new,
            })
        })
        .collect())
}

fn counted(change: &RevisionChange) -> bool {
    let size = |entry: &Option<ZoneEntry>| entry.as_ref().map_or(0, |entry| entry.size_bytes);
    size(&change.old).saturating_add(size(&change.new)) <= MAX_COUNTED_FILE_BYTES
}

pub(super) fn counted_entries(changes: &[RevisionChange]) -> impl Iterator<Item = &ZoneEntry> {
    changes
        .iter()
        .filter(|change| counted(change))
        .flat_map(|change| [&change.old, &change.new])
        .flatten()
}

pub(super) async fn line_counts(
    state: &AppState,
    repo: &NativeRepo,
    changes: &[RevisionChange],
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
) -> Result<Vec<FileLineChanges>, ApiError> {
    let ids = counted_entries(changes)
        .map(|entry| entry.object_id)
        .collect();
    let blobs = storage::load_blobs(state, repo, ids, uploaded, MAX_COUNTED_BYTES).await?;
    let sides = changes
        .iter()
        .map(|change| {
            [&change.old, &change.new].map(|side| side.as_ref().map(|entry| entry.object_id))
        })
        .collect::<Vec<_>>();
    storage::blocking("count changed lines", move || {
        let bytes = |side: Option<ObjectId>| match side {
            Some(id) => blobs.get(&id).map(Vec::as_slice),
            None => Some(&[][..]),
        };
        sides
            .into_iter()
            .map(|[old, new]| match (bytes(old), bytes(new)) {
                (Some(old), Some(new)) => line_changes(old, new).map_or(
                    FileLineChanges::Binary,
                    |(additions, deletions)| FileLineChanges::Text {
                        additions,
                        deletions,
                    },
                ),
                _ => FileLineChanges::Binary,
            })
            .collect()
    })
    .await
}

pub(super) async fn diff_stat(
    state: &AppState,
    repo: &NativeRepo,
    changes: &[RevisionChange],
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
) -> Result<RevisionDiffStat, ApiError> {
    let lines = line_counts(state, repo, changes, uploaded).await?;
    let mut builder = RevisionDiffStatBuilder::new(
        crate::use_cases::request_revision_list::MAX_REQUEST_INSPECTION_PATHS,
    );
    for (change, lines) in changes.iter().zip(lines) {
        builder.add(FileDiffStat {
            path: change.path.clone(),
            lines,
            renamed_from: None,
        });
    }
    Ok(builder.finish())
}
