use crate::{
    compression::{self, FrameEncoding},
    error::VcsError,
    id::{ObjectId, blob_id},
};

pub const OBJECT_FRAMES_MAGIC: [u8; 4] = *b"SVOF";
pub const OBJECT_FRAMES_VERSION: u16 = 1;
pub const OBJECT_FRAMES_VERSION_V2: u16 = 2;
pub const OBJECT_FRAMES_VERSION_HEADER: &str = "x-scope-object-frames";
pub const OBJECT_FRAMES_CONTENT_TYPE: &str = "application/octet-stream";
const HEADER_BYTES: usize = 10;
const FRAME_HEADER_BYTES: usize = ObjectId::LEN + 8;
const V2_PREFIX_BYTES: usize = 9;

fn validate_version(version: u16) -> Result<(), VcsError> {
    match version {
        OBJECT_FRAMES_VERSION | OBJECT_FRAMES_VERSION_V2 => Ok(()),
        other => Err(VcsError::UnsupportedVersion(other)),
    }
}

pub fn object_frames_header(version: u16, count: usize) -> Result<[u8; HEADER_BYTES], VcsError> {
    validate_version(version)?;
    let count = u32::try_from(count).map_err(|_| VcsError::Malformed("object frames"))?;
    let mut header = [0_u8; HEADER_BYTES];
    header[..4].copy_from_slice(&OBJECT_FRAMES_MAGIC);
    header[4..6].copy_from_slice(&version.to_le_bytes());
    header[6..10].copy_from_slice(&count.to_le_bytes());
    Ok(header)
}

pub struct ObjectFrameEncoder {
    version: u16,
    compressor: Option<zstd::bulk::Compressor<'static>>,
}

impl ObjectFrameEncoder {
    pub fn new(version: u16) -> Result<Self, VcsError> {
        validate_version(version)?;
        let compressor = (version == OBJECT_FRAMES_VERSION_V2)
            .then(compression::new_compressor)
            .transpose()?;
        Ok(Self {
            version,
            compressor,
        })
    }

    pub fn encode_into(
        &mut self,
        out: &mut Vec<u8>,
        id: &ObjectId,
        bytes: &[u8],
    ) -> Result<(), VcsError> {
        let mut prefix = [0_u8; V2_PREFIX_BYTES];
        let compressed;
        let (prefix, stored): (&[u8], &[u8]) = match self.version {
            OBJECT_FRAMES_VERSION => (&[], bytes),
            OBJECT_FRAMES_VERSION_V2 => {
                let compressor = self
                    .compressor
                    .as_mut()
                    .ok_or(VcsError::UnsupportedVersion(self.version))?;
                compressed = compression::compress_with(compressor, bytes)?;
                let (encoding, stored) = if compressed.len() < bytes.len() {
                    (FrameEncoding::Zstd, compressed.as_slice())
                } else {
                    (FrameEncoding::Raw, bytes)
                };
                prefix[0] = encoding.flag();
                prefix[1..9].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
                (&prefix, stored)
            }
            other => return Err(VcsError::UnsupportedVersion(other)),
        };
        let payload = prefix.len() + stored.len();
        out.reserve(FRAME_HEADER_BYTES + payload);
        out.extend_from_slice(id.as_bytes());
        out.extend_from_slice(&(payload as u64).to_le_bytes());
        out.extend_from_slice(prefix);
        out.extend_from_slice(stored);
        Ok(())
    }

    pub fn encode(&mut self, id: &ObjectId, bytes: &[u8]) -> Result<Vec<u8>, VcsError> {
        let mut frame = Vec::new();
        self.encode_into(&mut frame, id, bytes)?;
        Ok(frame)
    }
}

pub fn encode_object_frames(
    version: u16,
    objects: &[(ObjectId, &[u8])],
) -> Result<Vec<u8>, VcsError> {
    let header = object_frames_header(version, objects.len())?;
    let mut encoder = ObjectFrameEncoder::new(version)?;
    let mut encoded = Vec::with_capacity(HEADER_BYTES);
    encoded.extend_from_slice(&header);
    for (id, bytes) in objects {
        encoder.encode_into(&mut encoded, id, bytes)?;
    }
    Ok(encoded)
}

pub(crate) struct Cursor<'a>(pub(crate) &'a [u8], pub(crate) &'static str);

impl<'a> Cursor<'a> {
    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8], VcsError> {
        if len > self.0.len() {
            return Err(VcsError::Malformed(self.1));
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], VcsError> {
        self.take(N)?
            .try_into()
            .map_err(|_| VcsError::Malformed(self.1))
    }

    fn len(&mut self) -> Result<usize, VcsError> {
        usize::try_from(u64::from_le_bytes(self.array()?)).map_err(|_| VcsError::Malformed(self.1))
    }
}

pub fn decode_object_frames(
    encoded: &[u8],
    max_raw_bytes: u64,
) -> Result<Vec<(ObjectId, Vec<u8>)>, VcsError> {
    let mut cursor = Cursor(encoded, "object frames");
    if cursor.array::<4>()? != OBJECT_FRAMES_MAGIC {
        return Err(VcsError::Malformed("object frames"));
    }
    let version = u16::from_le_bytes(cursor.array()?);
    validate_version(version)?;
    let count = u32::from_le_bytes(cursor.array()?) as usize;
    if count > cursor.0.len() / FRAME_HEADER_BYTES {
        return Err(VcsError::Malformed("object frames"));
    }
    let mut budget = max_raw_bytes;
    let mut objects = Vec::with_capacity(count);
    for _ in 0..count {
        let id = ObjectId::from_bytes(cursor.array()?);
        let len = cursor.len()?;
        let mut payload = Cursor(cursor.take(len)?, "object frames");
        let (encoding, raw_len) = if version == OBJECT_FRAMES_VERSION {
            (FrameEncoding::Raw, len)
        } else {
            let [flag] = payload.array()?;
            (FrameEncoding::from_flag(flag)?, payload.len()?)
        };
        budget = budget
            .checked_sub(raw_len as u64)
            .ok_or(VcsError::OutputLimitExceeded {
                limit: max_raw_bytes,
            })?;
        let bytes = compression::decode(encoding, payload.0, raw_len)?;
        if blob_id(&bytes) != id {
            return Err(VcsError::Integrity("object frame"));
        }
        objects.push((id, bytes));
    }
    if !cursor.0.is_empty() {
        return Err(VcsError::Malformed("object frames"));
    }
    Ok(objects)
}
