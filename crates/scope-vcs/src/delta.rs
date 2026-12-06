use crate::{
    codec::{ByteReader, ByteWriter},
    error::VcsError,
    id::{ChangeId, FileMode, HashDomain, ObjectId},
};
use scope_domain::policy::{ScopePath, without_hfs_ignored_characters};
use serde::{Deserialize, Serialize};

const UPSERT_TAG: u8 = 1;
const DELETE_TAG: u8 = 2;
const DELTA_FORMAT_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DeltaOp {
    Upsert {
        path: ScopePath,
        mode: FileMode,
        object_id: ObjectId,
        size_bytes: u64,
    },
    Delete {
        path: ScopePath,
    },
}

fn is_ntfs_dot_git(component: &str) -> bool {
    let component = component.to_ascii_lowercase();
    let suffix = component
        .strip_prefix(".git")
        .or_else(|| component.strip_prefix("git~1"));
    let Some(suffix) = suffix else {
        return false;
    };
    let suffix = suffix.trim_start_matches([' ', '.']);
    suffix.is_empty() || suffix.starts_with(':')
}

fn is_dot_git_alias(component: &str) -> bool {
    is_ntfs_dot_git(component)
        || without_hfs_ignored_characters(component).eq_ignore_ascii_case(".git")
}

pub fn is_canonical_file_path(path: &ScopePath) -> bool {
    path != &ScopePath::root()
        && ScopePath::parse(path.as_str()).is_ok_and(|parsed| parsed.as_str() == path.as_str())
        && !path
            .as_str()
            .trim_start_matches('/')
            .split('/')
            .any(is_dot_git_alias)
}

impl DeltaOp {
    pub fn path(&self) -> &ScopePath {
        match self {
            Self::Upsert { path, .. } | Self::Delete { path } => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneDelta {
    pub zone_seq: u64,
    pub change_id: ChangeId,
    pub parent_seq: u64,
    pub author_id: String,
    pub message: String,
    pub occurred_at_unix: i64,
    pub ops: Vec<DeltaOp>,
}

impl ZoneDelta {
    pub fn sorted_ops(mut ops: Vec<DeltaOp>) -> Vec<DeltaOp> {
        ops.sort_by(|left, right| left.path().cmp(right.path()));
        ops
    }

    pub fn validate(&self) -> Result<(), VcsError> {
        if self.parent_seq.checked_add(1) != Some(self.zone_seq) {
            return Err(VcsError::InvalidDelta(format!(
                "zone sequence {} does not follow parent {}",
                self.zone_seq, self.parent_seq
            )));
        }
        if self.ops.is_empty() {
            return Err(VcsError::InvalidDelta("delta has no operations".into()));
        }
        for pair in self.ops.windows(2) {
            if pair[0].path() >= pair[1].path() {
                return Err(VcsError::InvalidDelta(format!(
                    "operations must be sorted with unique paths near {}",
                    pair[1].path()
                )));
            }
        }
        if let Some(invalid) = self
            .ops
            .iter()
            .find(|op| !is_canonical_file_path(op.path()))
        {
            return Err(VcsError::InvalidDelta(format!(
                "{} is not a canonical file path",
                invalid.path()
            )));
        }
        Ok(())
    }

    pub fn encode_canonical(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(128 + self.ops.len() * 64);
        writer
            .u8(DELTA_FORMAT_VERSION)
            .u64(self.zone_seq)
            .raw(self.change_id.as_bytes())
            .u64(self.parent_seq)
            .sized(self.author_id.as_bytes())
            .sized(self.message.as_bytes())
            .i64(self.occurred_at_unix)
            .u64(self.ops.len() as u64);
        for op in &self.ops {
            match op {
                DeltaOp::Upsert {
                    path,
                    mode,
                    object_id,
                    size_bytes,
                } => {
                    writer
                        .u8(UPSERT_TAG)
                        .path(path)
                        .mode(*mode)
                        .object_id(object_id)
                        .u64(*size_bytes);
                }
                DeltaOp::Delete { path } => {
                    writer.u8(DELETE_TAG).path(path);
                }
            }
        }
        writer.finish()
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "zone delta");
        if reader.u8()? != DELTA_FORMAT_VERSION {
            return Err(VcsError::Malformed("zone delta version"));
        }
        let zone_seq = reader.u64()?;
        let change_id = ChangeId::from_bytes(reader.array()?);
        let parent_seq = reader.u64()?;
        let author_id = reader.string()?;
        let message = reader.string()?;
        let occurred_at_unix = reader.i64()?;
        let count = reader.count(10)?;
        let mut ops = Vec::with_capacity(count);
        for _ in 0..count {
            ops.push(match reader.u8()? {
                UPSERT_TAG => DeltaOp::Upsert {
                    path: reader.path()?,
                    mode: reader.mode()?,
                    object_id: reader.object_id()?,
                    size_bytes: reader.u64()?,
                },
                DELETE_TAG => DeltaOp::Delete {
                    path: reader.path()?,
                },
                _ => return Err(VcsError::Malformed("zone delta operation")),
            });
        }
        reader.finish()?;
        Ok(Self {
            zone_seq,
            change_id,
            parent_seq,
            author_id,
            message,
            occurred_at_unix,
            ops,
        })
    }

    pub fn object_id(&self) -> ObjectId {
        ObjectId::hash(HashDomain::Delta, &self.encode_canonical())
    }
}
