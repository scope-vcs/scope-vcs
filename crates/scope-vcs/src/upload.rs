use crate::{
    error::VcsError,
    frames::{Cursor, OBJECT_FRAMES_VERSION_V2, decode_object_frames, encode_object_frames},
    wire::{ApplyRequest, MergeRequest, NativeRequestRevisionRequest, UploadedObject},
};
use serde::{Serialize, de::DeserializeOwned};

pub const UPLOAD_MAGIC: [u8; 4] = *b"SVUP";
pub const UPLOAD_VERSION: u16 = 1;
pub const UPLOAD_CONTENT_TYPE: &str = "application/octet-stream";

pub trait UploadRequest: Serialize + DeserializeOwned {
    fn uploads_mut(&mut self) -> &mut Vec<UploadedObject>;
}

impl UploadRequest for ApplyRequest {
    fn uploads_mut(&mut self) -> &mut Vec<UploadedObject> {
        &mut self.uploaded_objects
    }
}

impl UploadRequest for MergeRequest {
    fn uploads_mut(&mut self) -> &mut Vec<UploadedObject> {
        &mut self.uploaded_objects
    }
}

impl UploadRequest for NativeRequestRevisionRequest {
    fn uploads_mut(&mut self) -> &mut Vec<UploadedObject> {
        &mut self.uploaded_objects
    }
}

pub fn encode_upload<T: UploadRequest>(mut request: T) -> Result<Vec<u8>, VcsError> {
    let uploads = std::mem::take(request.uploads_mut());
    let metadata =
        serde_json::to_vec(&request).map_err(|_| VcsError::Malformed("upload metadata"))?;
    let metadata_len =
        u32::try_from(metadata.len()).map_err(|_| VcsError::Malformed("upload metadata"))?;
    let refs = uploads
        .iter()
        .map(|upload| (upload.object_id, upload.bytes.as_slice()))
        .collect::<Vec<_>>();
    let frames = encode_object_frames(OBJECT_FRAMES_VERSION_V2, &refs)?;
    let mut encoded = Vec::with_capacity(10 + metadata.len() + frames.len());
    encoded.extend_from_slice(&UPLOAD_MAGIC);
    encoded.extend_from_slice(&UPLOAD_VERSION.to_le_bytes());
    encoded.extend_from_slice(&metadata_len.to_le_bytes());
    encoded.extend_from_slice(&metadata);
    encoded.extend_from_slice(&frames);
    Ok(encoded)
}

pub fn decode_upload<T: UploadRequest>(
    encoded: &[u8],
    max_metadata_bytes: usize,
    max_raw_bytes: u64,
) -> Result<T, VcsError> {
    let mut cursor = Cursor(encoded, "upload");
    if cursor.array::<4>()? != UPLOAD_MAGIC {
        return Err(VcsError::Malformed("upload"));
    }
    let version = u16::from_le_bytes(cursor.array()?);
    if version != UPLOAD_VERSION {
        return Err(VcsError::UnsupportedVersion(version));
    }
    let metadata_len = u32::from_le_bytes(cursor.array()?) as usize;
    if metadata_len > cursor.0.len() {
        return Err(VcsError::Malformed("upload"));
    }
    if metadata_len > max_metadata_bytes {
        return Err(VcsError::OutputLimitExceeded {
            limit: max_metadata_bytes as u64,
        });
    }
    let mut request: T = serde_json::from_slice(cursor.take(metadata_len)?)
        .map_err(|_| VcsError::Malformed("upload metadata"))?;
    if !request.uploads_mut().is_empty() {
        return Err(VcsError::Malformed("upload metadata"));
    }
    let objects = decode_object_frames(cursor.0, max_raw_bytes)?;
    request.uploads_mut().extend(
        objects
            .into_iter()
            .map(|(object_id, bytes)| UploadedObject { object_id, bytes }),
    );
    Ok(request)
}
