use crate::{
    BackendError, MultipartUpload, ObjectBackend, ObjectRange, RemoteReader, UploadedPart,
    backend::range_len,
};
use async_trait::async_trait;
use bytes::Bytes;
use std::{collections::HashMap, ops::Range, sync::Mutex};

#[derive(Default)]
pub struct MemoryBackend {
    state: Mutex<MemoryState>,
}

#[derive(Default)]
struct MemoryState {
    next_upload_id: u64,
    uploads: HashMap<String, MemoryUpload>,
    objects: HashMap<String, Bytes>,
}

struct MemoryUpload {
    key: String,
    parts: HashMap<i32, Bytes>,
}

impl MemoryBackend {
    #[expect(clippy::expect_used)]
    fn state(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.state
            .lock()
            .expect("memory backend state is never poisoned because no holder panics")
    }
}

#[async_trait]
impl ObjectBackend for MemoryBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        self.state().objects.insert(key.to_string(), bytes);
        Ok(())
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        let mut state = self.state();
        state.next_upload_id += 1;
        let upload_id = state.next_upload_id.to_string();
        state.uploads.insert(
            upload_id.clone(),
            MemoryUpload {
                key: key.to_string(),
                parts: HashMap::new(),
            },
        );
        Ok(MultipartUpload {
            key: key.to_string(),
            upload_id,
        })
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError> {
        let mut state = self.state();
        let pending = state
            .uploads
            .get_mut(&upload.upload_id)
            .ok_or_else(|| BackendError::new("multipart upload does not exist"))?;
        if pending.key != upload.key {
            return Err(BackendError::new("multipart upload key does not match"));
        }
        pending.parts.insert(part_number, bytes);
        Ok(UploadedPart {
            part_number,
            etag: format!("memory-{part_number}"),
        })
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        let mut state = self.state();
        let mut pending = state
            .uploads
            .remove(&upload.upload_id)
            .ok_or_else(|| BackendError::new("multipart upload does not exist"))?;
        let mut object = Vec::new();
        for part in parts {
            let bytes = pending
                .parts
                .remove(&part.part_number)
                .ok_or_else(|| BackendError::new("multipart part does not exist"))?;
            object.extend_from_slice(&bytes);
        }
        state.objects.insert(upload.key, Bytes::from(object));
        Ok(())
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.state().uploads.remove(&upload.upload_id);
        Ok(())
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        self.state().uploads.retain(|_, upload| upload.key != key);
        Ok(())
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        let bytes = self
            .state()
            .objects
            .get(key)
            .cloned()
            .ok_or_else(|| BackendError::not_found(format!("object {key} not found")))?;
        Ok(Box::pin(std::io::Cursor::new(bytes)))
    }

    async fn read_range(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        range_len(&range)?;
        let state = self.state();
        let bytes = state
            .objects
            .get(key)
            .ok_or_else(|| BackendError::not_found(format!("object {key} not found")))?;
        let total_bytes = bytes.len() as u64;
        if range.end > total_bytes {
            return Err(BackendError::new("range exceeds object length"));
        }
        Ok(Some(ObjectRange {
            bytes: bytes.slice(range.start as usize..range.end as usize),
            total_bytes,
        }))
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.state().objects.remove(key);
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl MemoryBackend {
    pub fn object(&self, key: &str) -> Option<Bytes> {
        self.state().objects.get(key).cloned()
    }

    pub fn contains_bytes(&self, needle: &[u8]) -> bool {
        let stored: Vec<Bytes> = self.state().objects.values().cloned().collect();
        stored
            .iter()
            .any(|bytes| bytes.windows(needle.len()).any(|window| window == needle))
    }

    pub fn object_count(&self) -> usize {
        self.state().objects.len()
    }
}
