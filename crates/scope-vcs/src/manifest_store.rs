use crate::{
    codec::{ByteReader, ByteWriter},
    compression::{pack, unpack},
    error::VcsError,
    id::{HashDomain, ObjectId, SHARD_ROUTE_CONTEXT},
    manifest::{
        ManifestChange, ZoneEntry, ZoneManifest, decode_entries, diff_sorted, encode_entries,
    },
};
use scope_domain::policy::ScopePath;

pub const SHARD_THRESHOLD_ENTRIES: usize = 250_000;
pub const DEFAULT_SHARD_COUNT: u16 = 64;
const FLAT_TAG: u8 = 0;
const SHARDED_TAG: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShardPolicy {
    pub threshold_entries: usize,
    pub shard_count: u16,
}

impl Default for ShardPolicy {
    fn default() -> Self {
        Self {
            threshold_entries: SHARD_THRESHOLD_ENTRIES,
            shard_count: DEFAULT_SHARD_COUNT,
        }
    }
}

pub fn shard_index(path: &ScopePath, shard_count: u16) -> usize {
    let mut hasher = blake3::Hasher::new_derive_key(SHARD_ROUTE_CONTEXT);
    hasher.update(path.as_str().as_bytes());
    let mut prefix = [0_u8; 8];
    prefix.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    let buckets = u64::from(shard_count.max(1));
    (u64::from_le_bytes(prefix) % buckets) as usize
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestShard {
    pub id: ObjectId,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShardedManifestRoot {
    pub entry_count: u64,
    pub shard_ids: Vec<ObjectId>,
}

impl ShardedManifestRoot {
    fn encode_canonical(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(17 + self.shard_ids.len() * 32);
        writer
            .u8(SHARDED_TAG)
            .u64(self.entry_count)
            .u64(self.shard_ids.len() as u64);
        for id in &self.shard_ids {
            writer.object_id(id);
        }
        writer.finish()
    }

    fn decode_body(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "sharded manifest root");
        let entry_count = reader.u64()?;
        let count = reader.count(32)?;
        if count == 0 || count > usize::from(u16::MAX) {
            return Err(VcsError::Malformed("sharded manifest shard count"));
        }
        let shard_ids = (0..count)
            .map(|_| reader.object_id())
            .collect::<Result<Vec<_>, _>>()?;
        reader.finish()?;
        Ok(Self {
            entry_count,
            shard_ids,
        })
    }

    pub fn shard_count(&self) -> u16 {
        u16::try_from(self.shard_ids.len()).unwrap_or(u16::MAX)
    }

    pub fn changed_shards(&self, after: &Self) -> Option<Vec<usize>> {
        (self.shard_ids.len() == after.shard_ids.len()).then(|| {
            self.shard_ids
                .iter()
                .zip(&after.shard_ids)
                .enumerate()
                .filter(|(_, (before, after))| before != after)
                .map(|(index, _)| index)
                .collect()
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestLayout {
    Flat,
    Sharded {
        root: ShardedManifestRoot,
        shards: Vec<ManifestShard>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredManifest {
    pub id: ObjectId,
    pub root_payload: Vec<u8>,
    pub layout: ManifestLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestRoot {
    Flat(ZoneManifest),
    Sharded(ShardedManifestRoot),
}

impl StoredManifest {
    pub fn store(manifest: &ZoneManifest, policy: ShardPolicy) -> Result<Self, VcsError> {
        if manifest.len() < policy.threshold_entries || policy.shard_count < 2 {
            let mut canonical = vec![FLAT_TAG];
            canonical.extend_from_slice(&manifest.encode_canonical());
            return Ok(Self {
                id: ObjectId::hash(HashDomain::Manifest, &canonical),
                root_payload: pack(&canonical)?,
                layout: ManifestLayout::Flat,
            });
        }
        let mut buckets = vec![Vec::new(); usize::from(policy.shard_count)];
        for entry in manifest.entries() {
            buckets[shard_index(&entry.path, policy.shard_count)].push(entry.clone());
        }
        let shards = buckets
            .iter()
            .map(|entries| {
                let canonical = encode_entries(entries);
                Ok(ManifestShard {
                    id: ObjectId::hash(HashDomain::Shard, &canonical),
                    payload: pack(&canonical)?,
                })
            })
            .collect::<Result<Vec<_>, VcsError>>()?;
        let root = ShardedManifestRoot {
            entry_count: manifest.len() as u64,
            shard_ids: shards.iter().map(|shard| shard.id).collect(),
        };
        let canonical = root.encode_canonical();
        Ok(Self {
            id: ObjectId::hash(HashDomain::Manifest, &canonical),
            root_payload: pack(&canonical)?,
            layout: ManifestLayout::Sharded { root, shards },
        })
    }

    pub fn is_sharded(&self) -> bool {
        matches!(self.layout, ManifestLayout::Sharded { .. })
    }
}

pub fn open_manifest_root(id: &ObjectId, root_payload: &[u8]) -> Result<ManifestRoot, VcsError> {
    let canonical = unpack(root_payload)?;
    if ObjectId::hash(HashDomain::Manifest, &canonical) != *id {
        return Err(VcsError::Integrity("zone manifest"));
    }
    match canonical.split_first() {
        Some((&FLAT_TAG, body)) => ZoneManifest::decode_canonical(body).map(ManifestRoot::Flat),
        Some((&SHARDED_TAG, body)) => {
            ShardedManifestRoot::decode_body(body).map(ManifestRoot::Sharded)
        }
        Some(_) | None => Err(VcsError::Malformed("zone manifest layout")),
    }
}

pub fn open_shard(
    id: &ObjectId,
    payload: &[u8],
    shard_position: usize,
    shard_count: u16,
) -> Result<Vec<ZoneEntry>, VcsError> {
    let canonical = unpack(payload)?;
    if ObjectId::hash(HashDomain::Shard, &canonical) != *id {
        return Err(VcsError::Integrity("manifest shard"));
    }
    let entries = decode_entries(&canonical)?;
    if entries.windows(2).any(|pair| pair[0].path >= pair[1].path)
        || entries
            .iter()
            .any(|entry| shard_index(&entry.path, shard_count) != shard_position)
    {
        return Err(VcsError::Integrity("manifest shard routing"));
    }
    Ok(entries)
}

pub fn load_manifest(
    id: &ObjectId,
    root_payload: &[u8],
    mut load_shard: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
) -> Result<ZoneManifest, VcsError> {
    let root = match open_manifest_root(id, root_payload)? {
        ManifestRoot::Flat(manifest) => return Ok(manifest),
        ManifestRoot::Sharded(root) => root,
    };
    let mut entries = Vec::new();
    for (position, shard_id) in root.shard_ids.iter().enumerate() {
        let payload = load_shard(shard_id)?;
        entries.extend(open_shard(
            shard_id,
            &payload,
            position,
            root.shard_count(),
        )?);
    }
    if entries.len() as u64 != root.entry_count {
        return Err(VcsError::Integrity("sharded manifest entry count"));
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    ZoneManifest::from_sorted_checked(entries)
}

pub fn diff_sharded(
    before: &ShardedManifestRoot,
    after: &ShardedManifestRoot,
    mut load_shard: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
) -> Result<Vec<ManifestChange>, VcsError> {
    let Some(changed) = before.changed_shards(after) else {
        return Err(VcsError::Malformed(
            "sharded manifests use different shard counts",
        ));
    };
    let mut changes = Vec::new();
    for position in changed {
        let old_id = &before.shard_ids[position];
        let new_id = &after.shard_ids[position];
        let old = open_shard(old_id, &load_shard(old_id)?, position, before.shard_count())?;
        let new = open_shard(new_id, &load_shard(new_id)?, position, after.shard_count())?;
        changes.extend(diff_sorted(&old, &new));
    }
    changes.sort_by(|left, right| left.path().cmp(right.path()));
    Ok(changes)
}
