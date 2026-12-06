use crate::{
    delta::DeltaOp,
    error::VcsError,
    id::{FileMode, ObjectId, blob_id},
    line_merge::{LineMerge, looks_binary, merge_lines},
    manifest::ZoneEntry,
};
use scope_domain::policy::ScopePath;
use serde::{Deserialize, Serialize};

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
    pub fn of_op(op: &DeltaOp) -> Option<Self> {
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
pub enum MergeConflictKind {
    Content,
    Binary,
    AddAdd,
    DeleteModify,
    ModifyDelete,
    Mode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeConflict {
    pub path: ScopePath,
    pub base: Option<VersionSide>,
    pub ours: Option<VersionSide>,
    pub theirs: Option<VersionSide>,
    pub kind: MergeConflictKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedBlob {
    pub object_id: ObjectId,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZoneMergeOutcome {
    pub ops: Vec<DeltaOp>,
    pub conflicts: Vec<MergeConflict>,
    pub merged_blobs: Vec<MergedBlob>,
}

pub trait MainHistory {
    fn last_modified(&self, path: &ScopePath) -> Option<u64>;
    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide>;
    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide>;
}

pub fn merge_zone_deltas<H: MainHistory + ?Sized>(
    base_seq: u64,
    history: &H,
    req_ops: &[DeltaOp],
    mut load_blob: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
) -> Result<ZoneMergeOutcome, VcsError> {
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
            continue;
        }
        let sides = Sides {
            path,
            base: history.base_entry(path),
            ours: history.head_entry(path),
            theirs: VersionSide::of_op(op),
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
    }
    Ok(outcome)
}

enum Resolution {
    Unchanged,
    Apply(DeltaOp),
    Merged(DeltaOp, MergedBlob),
    Conflict(MergeConflictKind),
}

struct Sides<'a> {
    path: &'a ScopePath,
    base: Option<VersionSide>,
    ours: Option<VersionSide>,
    theirs: Option<VersionSide>,
}

impl Sides<'_> {
    fn conflict(&self, kind: MergeConflictKind) -> MergeConflict {
        MergeConflict {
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
            (None, _, _) => return Ok(Resolution::Conflict(MergeConflictKind::AddAdd)),
            (Some(_), None, _) => return Ok(Resolution::Conflict(MergeConflictKind::DeleteModify)),
            (Some(_), Some(_), None) => {
                return Ok(Resolution::Conflict(MergeConflictKind::ModifyDelete));
            }
        };
        let Some(mode) = merge_mode(base.mode, ours.mode, theirs.mode) else {
            return Ok(Resolution::Conflict(MergeConflictKind::Mode));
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
            return Ok(Resolution::Conflict(MergeConflictKind::Content));
        }
        let base_bytes = load_verified(load_blob, &base.object_id)?;
        let ours_bytes = load_verified(load_blob, &ours.object_id)?;
        let theirs_bytes = load_verified(load_blob, &theirs.object_id)?;
        if [&base_bytes, &ours_bytes, &theirs_bytes]
            .iter()
            .any(|bytes| looks_binary(bytes))
        {
            return Ok(Resolution::Conflict(MergeConflictKind::Binary));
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
            LineMerge::Conflict => Resolution::Conflict(MergeConflictKind::Content),
        })
    }
}

fn load_verified(
    load_blob: &mut impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
    id: &ObjectId,
) -> Result<Vec<u8>, VcsError> {
    let bytes = load_blob(id)?;
    if blob_id(&bytes) != *id {
        return Err(VcsError::Integrity("merge input blob"));
    }
    Ok(bytes)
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
