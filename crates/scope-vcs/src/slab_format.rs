use crate::{
    codec::{ByteReader, ByteWriter},
    compression::FrameEncoding,
    error::VcsError,
    id::ObjectId,
    keys::{NONCE_BYTES, WRAPPED_KEY_BYTES, WrappedSlabKey},
};
use scope_domain::views::ZoneId;

pub(crate) const SLAB_MAGIC: [u8; 8] = *b"SVCSLAB1";
pub(crate) const SLAB_FOOTER_MAGIC: [u8; 8] = *b"SVCSEND1";
pub(crate) const SLAB_FORMAT_VERSION: u16 = 1;
pub const SLAB_ID_BYTES: usize = 16;
pub const WRAPPED_SLAB_KEY_BYTES: usize = WRAPPED_KEY_BYTES + NONCE_BYTES;
pub const FRAME_ENTRY_BYTES: usize = 17;
pub(crate) const HEADER_BYTES: usize = 8 + 2 + SLAB_ID_BYTES + 4 + WRAPPED_SLAB_KEY_BYTES;
pub(crate) const FOOTER_BYTES: usize = 8 + 4 + 4 + 4 + 8;
const FRAME_NONCE_MARKER: u8 = 1;
const INDEX_NONCE_MARKER: u8 = 2;
const BLOB_OBJECT_KIND: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlabObjectLocation {
    pub frame_index: u32,
    pub offset_in_frame: u32,
    pub length: u32,
}

pub(crate) struct SlabHeader {
    pub(crate) slab_id: [u8; SLAB_ID_BYTES],
    pub(crate) key_version: u32,
    pub(crate) wrapped_key: WrappedSlabKey,
}

pub fn slab_key_version(bytes: &[u8]) -> Result<u32, VcsError> {
    let header = bytes
        .get(..HEADER_BYTES)
        .ok_or(VcsError::Malformed("slab header"))?;
    Ok(SlabHeader::decode(header)?.key_version)
}

impl SlabHeader {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(HEADER_BYTES);
        writer
            .raw(&SLAB_MAGIC)
            .u16(SLAB_FORMAT_VERSION)
            .raw(&self.slab_id)
            .u32(self.key_version)
            .raw(&self.wrapped_key.ciphertext)
            .raw(&self.wrapped_key.nonce);
        writer.finish()
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "slab header");
        if reader.array::<8>()? != SLAB_MAGIC {
            return Err(VcsError::Malformed("slab magic"));
        }
        let version = reader.u16()?;
        if version != SLAB_FORMAT_VERSION {
            return Err(VcsError::UnsupportedVersion(version));
        }
        let header = Self {
            slab_id: reader.array()?,
            key_version: reader.u32()?,
            wrapped_key: WrappedSlabKey {
                ciphertext: reader.array()?,
                nonce: reader.array()?,
            },
        };
        reader.finish()?;
        Ok(header)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlabFooter {
    pub(crate) index_offset: u64,
    pub(crate) index_len: u32,
    pub(crate) frame_count: u32,
    pub(crate) object_count: u32,
}

impl SlabFooter {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut writer = ByteWriter::with_capacity(FOOTER_BYTES);
        writer
            .u64(self.index_offset)
            .u32(self.index_len)
            .u32(self.frame_count)
            .u32(self.object_count)
            .raw(&SLAB_FOOTER_MAGIC);
        writer.finish()
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "slab footer");
        let footer = Self {
            index_offset: reader.u64()?,
            index_len: reader.u32()?,
            frame_count: reader.u32()?,
            object_count: reader.u32()?,
        };
        if reader.array::<8>()? != SLAB_FOOTER_MAGIC {
            return Err(VcsError::Malformed("slab footer magic"));
        }
        reader.finish()?;
        Ok(footer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameEntry {
    pub offset: u64,
    pub stored_len: u32,
    pub raw_len: u32,
    pub encoding: FrameEncoding,
}

impl FrameEntry {
    pub fn encode(&self) -> [u8; FRAME_ENTRY_BYTES] {
        let mut writer = ByteWriter::with_capacity(FRAME_ENTRY_BYTES);
        writer
            .u64(self.offset)
            .u32(self.stored_len)
            .u32(self.raw_len)
            .u8(self.encoding.flag());
        let bytes = writer.finish();
        let mut out = [0_u8; FRAME_ENTRY_BYTES];
        out.copy_from_slice(&bytes);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "slab frame entry");
        let entry = Self {
            offset: reader.u64()?,
            stored_len: reader.u32()?,
            raw_len: reader.u32()?,
            encoding: FrameEncoding::from_flag(reader.u8()?)?,
        };
        reader.finish()?;
        Ok(entry)
    }
}

pub fn encode_frame_table(frames: &[FrameEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frames.len() * FRAME_ENTRY_BYTES);
    for frame in frames {
        out.extend_from_slice(&frame.encode());
    }
    out
}

pub(crate) struct SlabIndex {
    pub(crate) frames: Vec<FrameEntry>,
    pub(crate) objects: Vec<(ObjectId, SlabObjectLocation)>,
}

impl SlabIndex {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut writer =
            ByteWriter::with_capacity(16 + self.frames.len() * 17 + self.objects.len() * 45);
        writer.u64(self.frames.len() as u64);
        for frame in &self.frames {
            writer
                .u64(frame.offset)
                .u32(frame.stored_len)
                .u32(frame.raw_len)
                .u8(frame.encoding.flag());
        }
        writer.u64(self.objects.len() as u64);
        for (id, location) in &self.objects {
            writer
                .object_id(id)
                .u32(location.frame_index)
                .u32(location.offset_in_frame)
                .u32(location.length)
                .u8(BLOB_OBJECT_KIND);
        }
        writer.finish()
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, VcsError> {
        let mut reader = ByteReader::new(bytes, "slab index");
        let frame_count = reader.count(17)?;
        let mut frames = Vec::with_capacity(frame_count);
        for _ in 0..frame_count {
            frames.push(FrameEntry {
                offset: reader.u64()?,
                stored_len: reader.u32()?,
                raw_len: reader.u32()?,
                encoding: FrameEncoding::from_flag(reader.u8()?)?,
            });
        }
        let object_count = reader.count(45)?;
        let mut objects = Vec::with_capacity(object_count);
        for _ in 0..object_count {
            let id = reader.object_id()?;
            let location = SlabObjectLocation {
                frame_index: reader.u32()?,
                offset_in_frame: reader.u32()?,
                length: reader.u32()?,
            };
            if reader.u8()? != BLOB_OBJECT_KIND {
                return Err(VcsError::Malformed("slab object kind"));
            }
            objects.push((id, location));
        }
        reader.finish()?;
        Ok(Self { frames, objects })
    }
}

pub(crate) fn wrap_aad(slab_id: &[u8; SLAB_ID_BYTES], zone: &ZoneId, key_version: u32) -> Vec<u8> {
    let mut writer = ByteWriter::with_capacity(64);
    writer
        .raw(&SLAB_MAGIC)
        .u16(SLAB_FORMAT_VERSION)
        .raw(slab_id)
        .u32(key_version)
        .sized(zone.as_str().as_bytes());
    writer.finish()
}

pub(crate) fn frame_aad(
    slab_id: &[u8; SLAB_ID_BYTES],
    frame_index: u32,
    encoding: FrameEncoding,
) -> Vec<u8> {
    let mut writer = ByteWriter::with_capacity(SLAB_ID_BYTES + 5);
    writer.raw(slab_id).u32(frame_index).u8(encoding.flag());
    writer.finish()
}

pub(crate) fn index_aad(slab_id: &[u8; SLAB_ID_BYTES], footer: &SlabFooter) -> Vec<u8> {
    let mut writer = ByteWriter::with_capacity(SLAB_ID_BYTES + 20);
    writer
        .raw(slab_id)
        .u64(footer.index_offset)
        .u32(footer.index_len)
        .u32(footer.frame_count)
        .u32(footer.object_count);
    writer.finish()
}

pub(crate) fn frame_nonce(frame_index: u32) -> [u8; NONCE_BYTES] {
    let mut nonce = [0_u8; NONCE_BYTES];
    nonce[..4].copy_from_slice(&frame_index.to_le_bytes());
    nonce[NONCE_BYTES - 1] = FRAME_NONCE_MARKER;
    nonce
}

pub(crate) fn index_nonce() -> [u8; NONCE_BYTES] {
    let mut nonce = [0_u8; NONCE_BYTES];
    nonce[NONCE_BYTES - 1] = INDEX_NONCE_MARKER;
    nonce
}
