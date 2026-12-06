use crate::{
    error::VcsError,
    id::{ObjectId, blob_id},
};

pub const OBJECT_FRAMES_MAGIC: [u8; 4] = *b"SVOF";
pub const OBJECT_FRAMES_VERSION: u16 = 1;
const HEADER_BYTES: usize = 10;
const FRAME_HEADER_BYTES: usize = ObjectId::LEN + 8;

pub fn encode_object_frames(objects: &[(ObjectId, &[u8])]) -> Vec<u8> {
    let payload = objects
        .iter()
        .map(|(_, bytes)| FRAME_HEADER_BYTES + bytes.len())
        .sum::<usize>();
    let mut encoded = Vec::with_capacity(HEADER_BYTES + payload);
    encoded.extend_from_slice(&OBJECT_FRAMES_MAGIC);
    encoded.extend_from_slice(&OBJECT_FRAMES_VERSION.to_le_bytes());
    encoded.extend_from_slice(&(objects.len() as u32).to_le_bytes());
    for (id, bytes) in objects {
        encoded.extend_from_slice(id.as_bytes());
        encoded.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        encoded.extend_from_slice(bytes);
    }
    encoded
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], VcsError> {
        if len > self.0.len() {
            return Err(VcsError::Malformed("object frames"));
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], VcsError> {
        self.take(N)?
            .try_into()
            .map_err(|_| VcsError::Malformed("object frames"))
    }
}

pub fn decode_object_frames(encoded: &[u8]) -> Result<Vec<(ObjectId, Vec<u8>)>, VcsError> {
    let mut cursor = Cursor(encoded);
    if cursor.array::<4>()? != OBJECT_FRAMES_MAGIC {
        return Err(VcsError::Malformed("object frames"));
    }
    let version = u16::from_le_bytes(cursor.array()?);
    if version != OBJECT_FRAMES_VERSION {
        return Err(VcsError::UnsupportedVersion(version));
    }
    let count = u32::from_le_bytes(cursor.array()?) as usize;
    if count > cursor.0.len() / FRAME_HEADER_BYTES {
        return Err(VcsError::Malformed("object frames"));
    }
    let mut objects = Vec::with_capacity(count);
    for _ in 0..count {
        let id = ObjectId::from_bytes(cursor.array()?);
        let len = usize::try_from(u64::from_le_bytes(cursor.array()?))
            .map_err(|_| VcsError::Malformed("object frames"))?;
        let bytes = cursor.take(len)?;
        if blob_id(bytes) != id {
            return Err(VcsError::Integrity("object frame"));
        }
        objects.push((id, bytes.to_vec()));
    }
    if !cursor.0.is_empty() {
        return Err(VcsError::Malformed("object frames"));
    }
    Ok(objects)
}
