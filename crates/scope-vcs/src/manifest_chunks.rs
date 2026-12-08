use crate::{
    codec::ByteWriter,
    delta::{DeltaOp, ZoneDelta},
    error::VcsError,
    id::{HashDomain, ObjectId},
    manifest::{ZoneEntry, ZoneManifest},
};

const CHUNKED_ROOT_VERSION: u8 = 2;

pub fn manifest_id(bytes: &[u8]) -> ObjectId {
    ObjectId::hash(HashDomain::Manifest, bytes)
}

pub fn chunked_manifest_root(chunk_ids: &[ObjectId]) -> ObjectId {
    let mut writer = ByteWriter::with_capacity(9 + chunk_ids.len() * 32);
    writer.u8(CHUNKED_ROOT_VERSION).u64(chunk_ids.len() as u64);
    for id in chunk_ids {
        writer.object_id(id);
    }
    manifest_id(&writer.finish())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestChunk {
    pub key: String,
    pub manifest: ZoneManifest,
}

impl ManifestChunk {
    pub fn encode(&self) -> (ObjectId, Vec<u8>) {
        let bytes = self.manifest.encode_canonical();
        (manifest_id(&bytes), bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestChunking {
    pub target_entries: usize,
    pub max_entries: usize,
    pub threshold_entries: usize,
}

impl ManifestChunking {
    pub const DEFAULT: Self = Self {
        target_entries: 1024,
        max_entries: 2048,
        threshold_entries: 4096,
    };

    pub fn should_chunk(&self, entries: usize) -> bool {
        entries > self.threshold_entries
    }

    pub fn split(&self, key: String, manifest: ZoneManifest) -> Vec<ManifestChunk> {
        let mut entries = manifest.into_entries();
        if entries.len() <= self.max_entries {
            return vec![ManifestChunk {
                key,
                manifest: ZoneManifest::from_sorted_unchecked(entries),
            }];
        }
        let target = self.target_entries.max(1);
        let mut chunks = Vec::with_capacity(entries.len() / target + 1);
        let mut key = Some(key);
        while !entries.is_empty() {
            let rest = entries.split_off(target.min(entries.len()));
            let piece = std::mem::replace(&mut entries, rest);
            let piece_key = key
                .take()
                .unwrap_or_else(|| piece[0].path.as_str().to_string());
            chunks.push(ManifestChunk {
                key: piece_key,
                manifest: ZoneManifest::from_sorted_unchecked(piece),
            });
        }
        chunks
    }

    pub fn rechunk(&self, key: String, manifest: ZoneManifest) -> Vec<ManifestChunk> {
        if manifest.is_empty() && !key.is_empty() {
            return Vec::new();
        }
        self.split(key, manifest)
    }
}

pub fn owning_chunk(keys: &[String], path: &str) -> usize {
    keys.partition_point(|key| key.as_str() <= path)
        .saturating_sub(1)
}

pub fn group_ops_by_chunk(
    keys: &[String],
    delta: &ZoneDelta,
) -> Result<Vec<(usize, ZoneDelta)>, VcsError> {
    delta.validate()?;
    let mut groups: Vec<(usize, Vec<DeltaOp>)> = Vec::new();
    for op in &delta.ops {
        let index = owning_chunk(keys, op.path().as_str());
        match groups.last_mut() {
            Some((last, ops)) if *last == index => ops.push(op.clone()),
            _ => groups.push((index, vec![op.clone()])),
        }
    }
    Ok(groups
        .into_iter()
        .map(|(index, ops)| {
            let delta = ZoneDelta {
                zone_seq: delta.zone_seq,
                change_id: delta.change_id,
                parent_seq: delta.parent_seq,
                author_id: delta.author_id.clone(),
                message: delta.message.clone(),
                occurred_at_unix: delta.occurred_at_unix,
                ops,
            };
            (index, delta)
        })
        .collect())
}

pub fn remove_paths(manifest: ZoneManifest, removed: &[String]) -> ZoneManifest {
    debug_assert!(removed.windows(2).all(|pair| pair[0] <= pair[1]));
    let kept = manifest
        .into_entries()
        .into_iter()
        .filter(|entry| {
            removed
                .binary_search_by(|path| path.as_str().cmp(entry.path.as_str()))
                .is_err()
        })
        .collect();
    ZoneManifest::from_sorted_unchecked(kept)
}

pub fn concat_chunks(chunks: Vec<ZoneManifest>) -> Result<ZoneManifest, VcsError> {
    let mut entries: Vec<ZoneEntry> = Vec::new();
    for chunk in chunks {
        let chunk = chunk.into_entries();
        if let (Some(last), Some(first)) = (entries.last(), chunk.first())
            && last.path >= first.path
        {
            return Err(VcsError::Malformed("manifest chunk order"));
        }
        entries.extend(chunk);
    }
    ZoneManifest::from_entries(entries)
}
