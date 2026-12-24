use crate::{
    codec::{ByteReader, ByteWriter},
    delta::{DeltaOp, ZoneDelta},
    error::VcsError,
    id::{FileMode, ObjectId},
};
use scope_domain::policy::ScopePath;
use serde::{Deserialize, Serialize};

const MANIFEST_FORMAT_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneEntry {
    pub path: ScopePath,
    pub mode: FileMode,
    pub object_id: ObjectId,
    pub size_bytes: u64,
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

    pub(crate) fn from_sorted_unchecked(entries: Vec<ZoneEntry>) -> Self {
        Self { entries }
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

    pub fn apply_delta(mut self, delta: &ZoneDelta) -> Result<Self, VcsError> {
        delta.validate()?;
        let mut added = Vec::new();
        let mut deleted = Vec::new();
        for op in &delta.ops {
            match (op, self.position(op.path())) {
                (
                    DeltaOp::Upsert {
                        path,
                        mode,
                        object_id,
                        size_bytes,
                    },
                    position,
                ) => {
                    let entry = ZoneEntry {
                        path: path.clone(),
                        mode: *mode,
                        object_id: *object_id,
                        size_bytes: *size_bytes,
                    };
                    match position {
                        Ok(index) => self.entries[index] = entry,
                        Err(_) => added.push(entry),
                    }
                }
                (DeltaOp::Delete { .. }, Ok(index)) => deleted.push(index),
                (DeltaOp::Delete { path }, Err(_)) => {
                    return Err(VcsError::InvalidDelta(format!(
                        "cannot delete missing {path}"
                    )));
                }
            }
        }
        if !deleted.is_empty() {
            let mut deleted = deleted.into_iter().peekable();
            let mut index = 0;
            self.entries.retain(|_| {
                let kept = deleted.next_if_eq(&index).is_none();
                index += 1;
                kept
            });
        }
        if !added.is_empty() {
            self.entries.extend(added);
            self.entries
                .sort_by(|left, right| left.path.cmp(&right.path));
        }
        for op in &delta.ops {
            if matches!(op, DeltaOp::Upsert { .. }) {
                self.validate_path(op.path())?;
            }
        }
        Ok(self)
    }

    pub fn encode_canonical(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(9 + self.entries.len() * 96);
        writer
            .u8(MANIFEST_FORMAT_VERSION)
            .u64(self.entries.len() as u64);
        for entry in &self.entries {
            writer
                .path(&entry.path)
                .mode(entry.mode)
                .object_id(&entry.object_id)
                .u64(entry.size_bytes);
        }
        writer.finish()
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "zone manifest");
        if reader.u8()? != MANIFEST_FORMAT_VERSION {
            return Err(VcsError::Malformed("zone manifest version"));
        }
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
        if entries.windows(2).any(|pair| pair[0].path >= pair[1].path) {
            return Err(VcsError::Malformed("manifest order"));
        }
        let manifest = Self { entries };
        manifest.validate_all()?;
        Ok(manifest)
    }
}
