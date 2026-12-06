use crate::{
    codec::{ByteReader, ByteWriter},
    delta::{DeltaOp, ZoneDelta},
    error::VcsError,
    id::{FileMode, ObjectId},
};
use scope_domain::policy::ScopePath;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneEntry {
    pub path: ScopePath,
    pub mode: FileMode,
    pub object_id: ObjectId,
    pub size_bytes: u64,
}

impl ZoneEntry {
    pub fn same_version(&self, other: &Self) -> bool {
        self.mode == other.mode && self.object_id == other.object_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestChange {
    Added(ZoneEntry),
    Removed(ZoneEntry),
    Modified { before: ZoneEntry, after: ZoneEntry },
}

impl ManifestChange {
    pub fn path(&self) -> &ScopePath {
        match self {
            Self::Added(entry) | Self::Removed(entry) => &entry.path,
            Self::Modified { after, .. } => &after.path,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZoneManifest {
    entries: Vec<ZoneEntry>,
}

impl ZoneManifest {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_entries(mut entries: Vec<ZoneEntry>) -> Result<Self, VcsError> {
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        let manifest = Self { entries };
        manifest.validate_all()?;
        Ok(manifest)
    }

    pub fn entries(&self) -> &[ZoneEntry] {
        &self.entries
    }

    pub fn into_entries(self) -> Vec<ZoneEntry> {
        self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, path: &ScopePath) -> Option<&ZoneEntry> {
        self.position(path).ok().map(|index| &self.entries[index])
    }

    fn position(&self, path: &ScopePath) -> Result<usize, usize> {
        self.entries.binary_search_by(|entry| entry.path.cmp(path))
    }

    fn has_descendant(&self, path: &ScopePath) -> bool {
        let prefix = format!("{}/", path.as_str());
        let start = self
            .entries
            .partition_point(|entry| entry.path.as_str() < prefix.as_str());
        self.entries
            .get(start)
            .is_some_and(|entry| entry.path.as_str().starts_with(&prefix))
    }

    fn has_file_ancestor(&self, path: &ScopePath) -> bool {
        let raw = path.as_str();
        raw.match_indices('/')
            .filter(|(index, _)| *index > 0)
            .any(|(index, _)| {
                self.entries
                    .binary_search_by(|entry| entry.path.as_str().cmp(&raw[..index]))
                    .is_ok()
            })
    }

    fn validate_path(&self, path: &ScopePath) -> Result<(), VcsError> {
        if path == &ScopePath::root() || self.has_file_ancestor(path) || self.has_descendant(path) {
            return Err(VcsError::OverlappingPath(path.clone()));
        }
        Ok(())
    }

    fn validate_all(&self) -> Result<(), VcsError> {
        for pair in self.entries.windows(2) {
            if pair[0].path == pair[1].path {
                return Err(VcsError::OverlappingPath(pair[1].path.clone()));
            }
        }
        for entry in &self.entries {
            self.validate_path(&entry.path)?;
        }
        Ok(())
    }

    pub fn apply_delta(&self, delta: &ZoneDelta) -> Result<Self, VcsError> {
        delta.validate()?;
        let mut merged = Vec::with_capacity(self.entries.len() + delta.ops.len());
        let mut entries = self.entries.iter().peekable();
        for op in &delta.ops {
            while let Some(entry) = entries.next_if(|entry| &entry.path < op.path()) {
                merged.push(entry.clone());
            }
            let existing = entries.next_if(|entry| &entry.path == op.path());
            match (op, existing) {
                (
                    DeltaOp::Upsert {
                        path,
                        mode,
                        object_id,
                        size_bytes,
                    },
                    _,
                ) => merged.push(ZoneEntry {
                    path: path.clone(),
                    mode: *mode,
                    object_id: *object_id,
                    size_bytes: *size_bytes,
                }),
                (DeltaOp::Delete { .. }, Some(_)) => {}
                (DeltaOp::Delete { path }, None) => {
                    return Err(VcsError::InvalidDelta(format!(
                        "cannot delete missing {path}"
                    )));
                }
            }
        }
        merged.extend(entries.cloned());
        let next = Self { entries: merged };
        for op in &delta.ops {
            if matches!(op, DeltaOp::Upsert { .. }) {
                next.validate_path(op.path())?;
            }
        }
        Ok(next)
    }

    pub fn diff(&self, after: &Self) -> Vec<ManifestChange> {
        diff_sorted(&self.entries, &after.entries)
    }

    pub fn encode_canonical(&self) -> Vec<u8> {
        encode_entries(&self.entries)
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, VcsError> {
        Self::from_sorted_checked(decode_entries(bytes)?)
    }

    pub(crate) fn from_sorted_checked(entries: Vec<ZoneEntry>) -> Result<Self, VcsError> {
        if entries.windows(2).any(|pair| pair[0].path >= pair[1].path) {
            return Err(VcsError::Malformed("manifest order"));
        }
        let manifest = Self { entries };
        manifest.validate_all()?;
        Ok(manifest)
    }
}

pub(crate) fn diff_sorted(before: &[ZoneEntry], after: &[ZoneEntry]) -> Vec<ManifestChange> {
    let mut changes = Vec::new();
    let (mut left, mut right) = (0, 0);
    while left < before.len() || right < after.len() {
        let ordering = match (before.get(left), after.get(right)) {
            (Some(old), Some(new)) => old.path.cmp(&new.path),
            (Some(_), None) => Ordering::Less,
            (None, _) => Ordering::Greater,
        };
        match ordering {
            Ordering::Less => {
                changes.push(ManifestChange::Removed(before[left].clone()));
                left += 1;
            }
            Ordering::Greater => {
                changes.push(ManifestChange::Added(after[right].clone()));
                right += 1;
            }
            Ordering::Equal => {
                if before[left] != after[right] {
                    changes.push(ManifestChange::Modified {
                        before: before[left].clone(),
                        after: after[right].clone(),
                    });
                }
                left += 1;
                right += 1;
            }
        }
    }
    changes
}

pub(crate) fn encode_entries(entries: &[ZoneEntry]) -> Vec<u8> {
    let mut writer = ByteWriter::with_capacity(8 + entries.len() * 96);
    writer.u64(entries.len() as u64);
    for entry in entries {
        writer
            .path(&entry.path)
            .mode(entry.mode)
            .object_id(&entry.object_id)
            .u64(entry.size_bytes);
    }
    writer.finish()
}

pub(crate) fn decode_entries(bytes: &[u8]) -> Result<Vec<ZoneEntry>, VcsError> {
    let mut reader = ByteReader::new(bytes, "zone manifest");
    let count = reader.count(53)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(ZoneEntry {
            path: reader.path()?,
            mode: reader.mode()?,
            object_id: reader.object_id()?,
            size_bytes: reader.u64()?,
        });
    }
    reader.finish()?;
    Ok(entries)
}
