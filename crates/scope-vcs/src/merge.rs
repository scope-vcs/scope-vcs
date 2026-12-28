use crate::{
    delta::DeltaOp,
    error::VcsError,
    id::{FileMode, ObjectId, blob_id},
    line_merge::{LineMerge, looks_binary, merge_lines},
    line_room::with_room_for_lines,
    line_search::MergeWork,
    manifest::ZoneEntry,
};
use scope_domain::policy::ScopePath;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZoneMergeOutcome {
    pub ops: Vec<DeltaOp>,
    pub conflicts: Vec<MergeConflict>,
    pub merged_blobs: BTreeMap<ObjectId, Vec<u8>>,
}

#[derive(Clone, Copy)]
enum ContentMerge {
    Clean {
        object_id: ObjectId,
        size_bytes: u64,
    },
    Binary,
    Conflict,
}

struct ContentMerger<'a, L> {
    load_blob: L,
    work: &'a mut MergeWork,
    memo: BTreeMap<[ObjectId; 3], ContentMerge>,
    merged_blobs: &'a mut BTreeMap<ObjectId, Vec<u8>>,
    output_bytes: u64,
    max_output_bytes: u64,
}

impl<L: FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>> ContentMerger<'_, L> {
    fn merge(&mut self, sides: [VersionSide; 3]) -> Result<ContentMerge, VcsError> {
        let ids = sides.map(|side| side.object_id);
        if let Some(known) = self.memo.get(&ids) {
            return Ok(*known);
        }
        let bytes = sides.iter().map(|side| side.size_bytes).sum();
        if self.work.read_bytes(bytes).is_none() {
            return Ok(ContentMerge::Conflict);
        }
        let [base, ours, theirs] = ids;
        let base = load_verified(&mut self.load_blob, &base)?;
        let ours = load_verified(&mut self.load_blob, &ours)?;
        let theirs = load_verified(&mut self.load_blob, &theirs)?;
        let merged = if [&base, &ours, &theirs]
            .iter()
            .any(|bytes| looks_binary(bytes))
        {
            ContentMerge::Binary
        } else {
            match with_room_for_lines(&[&base, &ours, &theirs], || {
                merge_lines(&base, &ours, &theirs, self.work)
            })? {
                LineMerge::Clean(bytes) => {
                    let object_id = blob_id(&bytes);
                    let size_bytes = bytes.len() as u64;
                    if !self.merged_blobs.contains_key(&object_id) {
                        let next_bytes = self.output_bytes.saturating_add(size_bytes);
                        if next_bytes > self.max_output_bytes {
                            return Err(VcsError::OutputLimitExceeded {
                                limit: self.max_output_bytes,
                            });
                        }
                        self.output_bytes = next_bytes;
                        self.merged_blobs.insert(object_id, bytes);
                    }
                    ContentMerge::Clean {
                        object_id,
                        size_bytes,
                    }
                }
                LineMerge::Conflict => ContentMerge::Conflict,
            }
        };
        self.memo.insert(ids, merged);
        Ok(merged)
    }
}

pub trait MainHistory {
    fn changed_since(&self, path: &ScopePath, base_seq: u64) -> bool;
    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide>;
    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide>;
}

pub fn merge_zone_deltas<H: MainHistory + ?Sized>(
    base_seq: u64,
    history: &H,
    req_ops: &[DeltaOp],
    max_output_bytes: u64,
    work: &mut MergeWork,
    load_blob: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
) -> Result<ZoneMergeOutcome, VcsError> {
    if req_ops
        .windows(2)
        .any(|pair| pair[0].path() >= pair[1].path())
    {
        return Err(VcsError::InvalidDelta(
            "request operations must be sorted with unique paths".into(),
        ));
    }
    let mut ops = Vec::new();
    let mut conflicts = Vec::new();
    let mut merged_blobs = BTreeMap::new();
    let mut merger = ContentMerger {
        load_blob,
        work,
        memo: BTreeMap::new(),
        merged_blobs: &mut merged_blobs,
        output_bytes: 0,
        max_output_bytes,
    };
    for op in req_ops {
        let path = op.path();
        if !history.changed_since(path, base_seq) {
            ops.push(op.clone());
            continue;
        }
        let sides = Sides {
            path,
            base: history.base_entry(path),
            ours: history.head_entry(path),
            theirs: VersionSide::of_op(op),
        };
        match sides.resolve(&mut merger)? {
            Resolution::Unchanged => {}
            Resolution::Apply(op) => ops.push(op),
            Resolution::Conflict(kind) => conflicts.push(sides.conflict(kind)),
        }
    }
    Ok(ZoneMergeOutcome {
        ops,
        conflicts,
        merged_blobs,
    })
}

enum Resolution {
    Unchanged,
    Apply(DeltaOp),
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

    fn resolve<L: FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>>(
        &self,
        merger: &mut ContentMerger<'_, L>,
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
        let symlink_type_change = (ours.mode != base.mode || theirs.mode != base.mode)
            && [base.mode, ours.mode, theirs.mode].contains(&FileMode::Symlink);
        if symlink_type_change {
            return Ok(Resolution::Conflict(MergeConflictKind::Mode));
        }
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
        Ok(match merger.merge([base, ours, theirs])? {
            ContentMerge::Clean {
                object_id,
                size_bytes,
            } => Resolution::Apply(
                VersionSide {
                    mode,
                    object_id,
                    size_bytes,
                }
                .upsert(self.path),
            ),
            ContentMerge::Binary => Resolution::Conflict(MergeConflictKind::Binary),
            ContentMerge::Conflict => Resolution::Conflict(MergeConflictKind::Content),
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
