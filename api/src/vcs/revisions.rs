use super::{access::NativeRepo, storage};
use crate::{error::ApiError, state::AppState};
use scope_domain::{
    policy::ScopePath,
    requests::{FileDiffStat, FileLineChanges, RevisionDiffStat, RevisionDiffStatBuilder},
    views::ZoneId,
};
use scope_postgres::db::{NativeRequestRevision, NativeZoneOps};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry, line_changes};
use std::collections::{BTreeMap, BTreeSet};

const MAX_COUNTED_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_COUNTED_BYTES: u64 = 64 * 1024 * 1024;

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
    pub(super) fn base_of(
        revision: &'a NativeRequestRevision,
        parent: Option<&'a NativeRequestRevision>,
    ) -> Self {
        Self {
            base: &revision.base_zone_seqs,
            overlay: parent.map(|parent| &parent.zone_ops),
            ops: None,
        }
    }

    pub(super) fn head_of(
        revision: &'a NativeRequestRevision,
        parent: Option<&'a NativeRequestRevision>,
    ) -> Self {
        Self {
            ops: Some(&revision.zone_ops),
            ..Self::base_of(revision, parent)
        }
    }

    fn op(&self, zone: &ZoneId, path: &ScopePath) -> Option<&'a DeltaOp> {
        [self.ops, self.overlay]
            .into_iter()
            .flatten()
            .find_map(|ops| ops.get(zone)?.iter().find(|op| op.path() == path))
    }
}

fn applied(op: &DeltaOp) -> Option<ZoneEntry> {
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

pub(super) fn touched(ops: &[&NativeZoneOps]) -> BTreeMap<ZoneId, BTreeSet<ScopePath>> {
    let mut touched = BTreeMap::<ZoneId, BTreeSet<ScopePath>>::new();
    for (zone, ops) in ops.iter().flat_map(|ops| ops.iter()) {
        touched
            .entry(zone.clone())
            .or_default()
            .extend(ops.iter().map(|op| op.path().clone()));
    }
    touched
}

async fn resolve(
    state: &AppState,
    repo_id: &str,
    side: &RevisionSide<'_>,
    paths: &BTreeMap<ZoneId, BTreeSet<ScopePath>>,
) -> Result<BTreeMap<(ZoneId, ScopePath), Option<ZoneEntry>>, ApiError> {
    let mut resolved = BTreeMap::new();
    for (zone, paths) in paths {
        let mut from_base = Vec::new();
        for path in paths {
            match side.op(zone, path) {
                Some(op) => {
                    resolved.insert((zone.clone(), path.clone()), applied(op));
                }
                None => from_base.push(path.clone()),
            }
        }
        let seq = side.base.get(zone).copied().unwrap_or(0);
        let mut stored = if seq == 0 || from_base.is_empty() {
            BTreeMap::new()
        } else {
            state
                .metadata
                .native_vcs()
                .path_versions_at(repo_id, zone, &from_base, seq)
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
    (old, new): (RevisionSide<'_>, RevisionSide<'_>),
    paths: &BTreeMap<ZoneId, BTreeSet<ScopePath>>,
) -> Result<Vec<RevisionChange>, ApiError> {
    let mut before = resolve(state, repo_id, &old, paths).await?;
    let after = resolve(state, repo_id, &new, paths).await?;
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

pub(super) async fn load_blobs(
    state: &AppState,
    repo: &NativeRepo,
    ids: BTreeSet<ObjectId>,
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
    max_bytes: u64,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let mut blobs = BTreeMap::new();
    let mut stored = Vec::new();
    for id in ids {
        match uploaded.get(&id) {
            Some(bytes) => {
                blobs.insert(id, bytes.clone());
            }
            None => stored.push(id),
        }
    }
    if !stored.is_empty() {
        blobs.extend(storage::load_objects(state, repo, &stored, max_bytes).await?);
    }
    Ok(blobs)
}

fn counted(change: &RevisionChange) -> bool {
    let size = |entry: &Option<ZoneEntry>| entry.as_ref().map_or(0, |entry| entry.size_bytes);
    size(&change.old).saturating_add(size(&change.new)) <= MAX_COUNTED_FILE_BYTES
}

pub(super) async fn line_counts(
    state: &AppState,
    repo: &NativeRepo,
    changes: &[RevisionChange],
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
) -> Result<Vec<FileLineChanges>, ApiError> {
    let ids = changes
        .iter()
        .filter(|change| counted(change))
        .flat_map(|change| [&change.old, &change.new])
        .flatten()
        .map(|entry| entry.object_id)
        .collect();
    let blobs = load_blobs(state, repo, ids, uploaded, MAX_COUNTED_BYTES).await?;
    let bytes = |entry: &Option<ZoneEntry>| match entry {
        Some(entry) => blobs.get(&entry.object_id).map(Vec::as_slice),
        None => Some(&[][..]),
    };
    Ok(changes
        .iter()
        .map(|change| match (bytes(&change.old), bytes(&change.new)) {
            (Some(old), Some(new)) => {
                line_changes(old, new).map_or(FileLineChanges::Binary, |(additions, deletions)| {
                    FileLineChanges::Text {
                        additions,
                        deletions,
                    }
                })
            }
            _ => FileLineChanges::Binary,
        })
        .collect())
}

pub(super) async fn diff_stat(
    state: &AppState,
    repo: &NativeRepo,
    changes: &[RevisionChange],
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
) -> Result<RevisionDiffStat, ApiError> {
    let lines = line_counts(state, repo, changes, uploaded).await?;
    let mut builder = RevisionDiffStatBuilder::new(
        crate::use_cases::request_inspection_policy::MAX_REQUEST_INSPECTION_PATHS,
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
