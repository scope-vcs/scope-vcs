use crate::{
    chunking::blob_id,
    delta::DeltaOp,
    error::VcsError,
    id::{FileMode, ObjectId},
    line_merge::{LineMerge, looks_binary, merge_lines},
    manifest::{ZoneEntry, ZoneManifest},
    request_guard::RequestScope,
};
use scope_domain::policy::ScopePath;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionSide {
    pub mode: FileMode,
    pub object_id: ObjectId,
    pub size_bytes: u64,
}

impl From<&ZoneEntry> for VersionSide {
    fn from(entry: &ZoneEntry) -> Self {
        Self {
            mode: entry.mode,
            object_id: entry.object_id,
            size_bytes: entry.size_bytes,
        }
    }
}

impl VersionSide {
    fn of_op(op: &DeltaOp) -> Option<Self> {
        match op {
            DeltaOp::Upsert {
                mode,
                object_id,
                size_bytes,
                ..
            } => Some(Self {
                mode: *mode,
                object_id: *object_id,
                size_bytes: *size_bytes,
            }),
            DeltaOp::Delete { .. } => None,
        }
    }

    fn upsert(self, path: &ScopePath) -> DeltaOp {
        DeltaOp::Upsert {
            path: path.clone(),
            mode: self.mode,
            object_id: self.object_id,
            size_bytes: self.size_bytes,
        }
    }
}

fn same(left: Option<VersionSide>, right: Option<VersionSide>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.mode == right.mode && left.object_id == right.object_id,
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Content,
    Binary,
    AddAdd,
    DeleteModify,
    ModifyDelete,
    Mode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEntry {
    pub path: ScopePath,
    pub base: Option<VersionSide>,
    pub ours: Option<VersionSide>,
    pub theirs: Option<VersionSide>,
    pub kind: ConflictKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedBlob {
    pub object_id: ObjectId,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZoneMergeOutcome {
    pub ops: Vec<DeltaOp>,
    pub conflicts: Vec<ConflictEntry>,
    pub merged_blobs: Vec<MergedBlob>,
    pub fast_path_ops: usize,
    pub blob_reads: usize,
}

impl ZoneMergeOutcome {
    pub fn is_clean(&self) -> bool {
        self.conflicts.is_empty()
    }

    pub fn into_canonical_ops(self) -> Result<Vec<DeltaOp>, VcsError> {
        if self.conflicts.is_empty() {
            Ok(self.ops)
        } else {
            Err(VcsError::UnresolvedConflicts(
                self.conflicts
                    .into_iter()
                    .map(|conflict| conflict.path)
                    .collect(),
            ))
        }
    }
}

pub trait MainHistory {
    fn last_modified(&self, path: &ScopePath) -> Option<u64>;
    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide>;
    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide>;
}

pub struct ManifestHistory<'a, F> {
    pub base: &'a ZoneManifest,
    pub head: &'a ZoneManifest,
    pub last_modified: F,
}

impl<F: Fn(&ScopePath) -> Option<u64>> MainHistory for ManifestHistory<'_, F> {
    fn last_modified(&self, path: &ScopePath) -> Option<u64> {
        (self.last_modified)(path)
    }

    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.base.get(path).map(VersionSide::from)
    }

    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.head.get(path).map(VersionSide::from)
    }
}

pub fn merge_zone_deltas<H: MainHistory + ?Sized>(
    scope: &RequestScope<'_>,
    base_seq: u64,
    history: &H,
    req_ops: &[DeltaOp],
    mut load_blob: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
) -> Result<ZoneMergeOutcome, VcsError> {
    scope
        .check_ops(req_ops)
        .map_err(VcsError::RequestRejected)?;
    if req_ops
        .windows(2)
        .any(|pair| pair[0].path() >= pair[1].path())
    {
        return Err(VcsError::InvalidDelta(
            "request operations must be sorted with unique paths".into(),
        ));
    }
    let mut outcome = ZoneMergeOutcome::default();
    for op in req_ops {
        let path = op.path();
        if history
            .last_modified(path)
            .is_none_or(|modified| modified <= base_seq)
        {
            outcome.ops.push(op.clone());
            outcome.fast_path_ops += 1;
            continue;
        }
        let sides = Sides {
            path,
            base: history.base_entry(path),
            ours: history.head_entry(path),
            theirs: VersionSide::of_op(op),
            blob_reads: Cell::new(0),
        };
        match sides.resolve(&mut load_blob)? {
            Resolution::Unchanged => {}
            Resolution::Apply(op) => outcome.ops.push(op),
            Resolution::Merged(op, blob) => {
                outcome.ops.push(op);
                outcome.merged_blobs.push(blob);
            }
            Resolution::Conflict(kind) => outcome.conflicts.push(sides.conflict(kind)),
        }
        outcome.blob_reads += sides.blob_reads.get();
    }
    Ok(outcome)
}

enum Resolution {
    Unchanged,
    Apply(DeltaOp),
    Merged(DeltaOp, MergedBlob),
    Conflict(ConflictKind),
}

struct Sides<'a> {
    path: &'a ScopePath,
    base: Option<VersionSide>,
    ours: Option<VersionSide>,
    theirs: Option<VersionSide>,
    blob_reads: Cell<usize>,
}

impl Sides<'_> {
    fn conflict(&self, kind: ConflictKind) -> ConflictEntry {
        ConflictEntry {
            path: self.path.clone(),
            base: self.base,
            ours: self.ours,
            theirs: self.theirs,
            kind,
        }
    }

    fn resolve(
        &self,
        load_blob: &mut impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
    ) -> Result<Resolution, VcsError> {
        if same(self.ours, self.theirs) || same(self.base, self.theirs) {
            return Ok(Resolution::Unchanged);
        }
        if same(self.base, self.ours) {
            return Ok(Resolution::Apply(match self.theirs {
                Some(theirs) => theirs.upsert(self.path),
                None => DeltaOp::Delete {
                    path: self.path.clone(),
                },
            }));
        }
        let (base, ours, theirs) = match (self.base, self.ours, self.theirs) {
            (Some(base), Some(ours), Some(theirs)) => (base, ours, theirs),
            (None, _, _) => return Ok(Resolution::Conflict(ConflictKind::AddAdd)),
            (Some(_), None, _) => return Ok(Resolution::Conflict(ConflictKind::DeleteModify)),
            (Some(_), Some(_), None) => {
                return Ok(Resolution::Conflict(ConflictKind::ModifyDelete));
            }
        };
        let Some(mode) = merge_mode(base.mode, ours.mode, theirs.mode) else {
            return Ok(Resolution::Conflict(ConflictKind::Mode));
        };
        if let Some(chosen) = merge_object(base, ours, theirs) {
            let merged = VersionSide { mode, ..chosen };
            return Ok(if same(Some(merged), Some(ours)) {
                Resolution::Unchanged
            } else {
                Resolution::Apply(merged.upsert(self.path))
            });
        }
        if [base.mode, ours.mode, theirs.mode].contains(&FileMode::Symlink) {
            return Ok(Resolution::Conflict(ConflictKind::Content));
        }
        let base_bytes = self.load_verified(load_blob, &base.object_id)?;
        let ours_bytes = self.load_verified(load_blob, &ours.object_id)?;
        let theirs_bytes = self.load_verified(load_blob, &theirs.object_id)?;
        if [&base_bytes, &ours_bytes, &theirs_bytes]
            .iter()
            .any(|bytes| looks_binary(bytes))
        {
            return Ok(Resolution::Conflict(ConflictKind::Binary));
        }
        Ok(match merge_lines(&base_bytes, &ours_bytes, &theirs_bytes) {
            LineMerge::Clean(bytes) => {
                let merged = VersionSide {
                    mode,
                    object_id: blob_id(&bytes),
                    size_bytes: bytes.len() as u64,
                };
                Resolution::Merged(
                    merged.upsert(self.path),
                    MergedBlob {
                        object_id: merged.object_id,
                        bytes,
                    },
                )
            }
            LineMerge::Conflict => Resolution::Conflict(ConflictKind::Content),
        })
    }

    fn load_verified(
        &self,
        load_blob: &mut impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
        id: &ObjectId,
    ) -> Result<Vec<u8>, VcsError> {
        let bytes = load_blob(id)?;
        self.blob_reads.set(self.blob_reads.get() + 1);
        if blob_id(&bytes) != *id {
            return Err(VcsError::Integrity("merge input blob"));
        }
        Ok(bytes)
    }
}

fn merge_mode(base: FileMode, ours: FileMode, theirs: FileMode) -> Option<FileMode> {
    if ours == base || ours == theirs {
        Some(theirs)
    } else if theirs == base {
        Some(ours)
    } else {
        None
    }
}

fn merge_object(base: VersionSide, ours: VersionSide, theirs: VersionSide) -> Option<VersionSide> {
    if ours.object_id == base.object_id || ours.object_id == theirs.object_id {
        Some(theirs)
    } else if theirs.object_id == base.object_id {
        Some(ours)
    } else {
        None
    }
}
