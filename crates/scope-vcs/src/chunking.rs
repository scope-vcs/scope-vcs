use crate::{
    codec::{ByteReader, ByteWriter},
    error::VcsError,
    id::{HashDomain, ObjectId},
};
use std::ops::Range;

pub const CHUNK_THRESHOLD_BYTES: usize = 256 * 1024;
pub const CHUNK_MIN_BYTES: usize = 64 * 1024;
pub const CHUNK_AVG_BYTES: usize = 256 * 1024;
pub const CHUNK_MAX_BYTES: usize = 1024 * 1024;
pub const CHUNKER_VERSION: u8 = 1;

const WHOLE_BLOB_TAG: u8 = 0;
const CHUNKED_BLOB_TAG: u8 = 1;
const AVG_BITS: u32 = CHUNK_AVG_BYTES.trailing_zeros();
const STRICT_MASK: u64 = top_bits_mask(AVG_BITS + 2);
const RELAXED_MASK: u64 = top_bits_mask(AVG_BITS - 2);
const GEAR: [u64; 256] = gear_table();

const fn top_bits_mask(bits: u32) -> u64 {
    !(u64::MAX >> bits)
}

const fn gear_table() -> [u64; 256] {
    let mut table = [0_u64; 256];
    let mut state: u64 = 0x5343_4f50_4556_4353;
    let mut index = 0;
    while index < 256 {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        table[index] = mixed ^ (mixed >> 31);
        index += 1;
    }
    table
}

fn next_cut(data: &[u8]) -> usize {
    let len = data.len();
    if len <= CHUNK_MIN_BYTES {
        return len;
    }
    let limit = len.min(CHUNK_MAX_BYTES);
    let normal = limit.min(CHUNK_AVG_BYTES);
    let mut hash = 0_u64;
    let mut index = CHUNK_MIN_BYTES;
    while index < normal {
        hash = (hash << 1).wrapping_add(GEAR[usize::from(data[index])]);
        if hash & STRICT_MASK == 0 {
            return index + 1;
        }
        index += 1;
    }
    while index < limit {
        hash = (hash << 1).wrapping_add(GEAR[usize::from(data[index])]);
        if hash & RELAXED_MASK == 0 {
            return index + 1;
        }
        index += 1;
    }
    limit
}

pub fn chunk_boundaries(data: &[u8]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < data.len() {
        let end = start + next_cut(&data[start..]);
        ranges.push(start..end);
        start = end;
    }
    ranges
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRef {
    pub id: ObjectId,
    pub bytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkManifest {
    pub total_bytes: u64,
    pub chunks: Vec<ChunkRef>,
}

impl ChunkManifest {
    pub fn encode_canonical(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(17 + self.chunks.len() * 36);
        writer
            .u8(CHUNKER_VERSION)
            .u64(self.total_bytes)
            .u64(self.chunks.len() as u64);
        for chunk in &self.chunks {
            writer.object_id(&chunk.id).u32(chunk.bytes);
        }
        writer.finish()
    }

    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "chunk manifest");
        if reader.u8()? != CHUNKER_VERSION {
            return Err(VcsError::Malformed("chunk manifest version"));
        }
        let total_bytes = reader.u64()?;
        let count = reader.count(36)?;
        let mut chunks = Vec::with_capacity(count);
        for _ in 0..count {
            chunks.push(ChunkRef {
                id: reader.object_id()?,
                bytes: reader.u32()?,
            });
        }
        reader.finish()?;
        let manifest = Self {
            total_bytes,
            chunks,
        };
        let summed: u64 = manifest
            .chunks
            .iter()
            .map(|chunk| u64::from(chunk.bytes))
            .sum();
        if summed != total_bytes {
            return Err(VcsError::Integrity("chunk manifest total"));
        }
        Ok(manifest)
    }

    pub fn blob_id(&self) -> ObjectId {
        ObjectId::hash_parts(
            HashDomain::Blob,
            &[&[CHUNKED_BLOB_TAG], &self.encode_canonical()],
        )
    }

    pub fn reassemble(
        &self,
        mut load_chunk: impl FnMut(&ObjectId) -> Result<Vec<u8>, VcsError>,
    ) -> Result<Vec<u8>, VcsError> {
        let capacity =
            usize::try_from(self.total_bytes).map_err(|_| VcsError::Malformed("chunk manifest"))?;
        let mut out = Vec::with_capacity(capacity);
        for chunk in &self.chunks {
            let bytes = load_chunk(&chunk.id)?;
            if bytes.len() != chunk.bytes as usize || chunk_id(&bytes) != chunk.id {
                return Err(VcsError::Integrity("chunk"));
            }
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    }
}

pub fn chunk_id(bytes: &[u8]) -> ObjectId {
    ObjectId::hash(HashDomain::Chunk, bytes)
}

pub fn whole_blob_id(bytes: &[u8]) -> ObjectId {
    ObjectId::hash_parts(HashDomain::Blob, &[&[WHOLE_BLOB_TAG], bytes])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobLayout {
    Whole,
    Chunked {
        manifest: ChunkManifest,
        ranges: Vec<Range<usize>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedBlob {
    pub id: ObjectId,
    pub size_bytes: u64,
    pub layout: BlobLayout,
}

impl PreparedBlob {
    pub fn chunk_payloads<'a>(&'a self, data: &'a [u8]) -> Vec<(ObjectId, &'a [u8])> {
        match &self.layout {
            BlobLayout::Whole => Vec::new(),
            BlobLayout::Chunked { manifest, ranges } => manifest
                .chunks
                .iter()
                .zip(ranges)
                .map(|(chunk, range)| (chunk.id, &data[range.clone()]))
                .collect(),
        }
    }
}

pub fn prepare_blob(data: &[u8]) -> PreparedBlob {
    let size_bytes = data.len() as u64;
    if data.len() < CHUNK_THRESHOLD_BYTES {
        return PreparedBlob {
            id: whole_blob_id(data),
            size_bytes,
            layout: BlobLayout::Whole,
        };
    }
    let ranges = chunk_boundaries(data);
    let chunks = ranges
        .iter()
        .map(|range| ChunkRef {
            id: chunk_id(&data[range.clone()]),
            bytes: range.len() as u32,
        })
        .collect();
    let manifest = ChunkManifest {
        total_bytes: size_bytes,
        chunks,
    };
    PreparedBlob {
        id: manifest.blob_id(),
        size_bytes,
        layout: BlobLayout::Chunked { manifest, ranges },
    }
}

pub fn blob_id(data: &[u8]) -> ObjectId {
    prepare_blob(data).id
}
