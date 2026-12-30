use crate::{BackendError, ObjectBackend, ObjectRange, RemoteReader, backend::range_len};
use async_trait::async_trait;
use bytes::Bytes;
use std::{collections::HashMap, ops::Range, sync::Mutex};

#[derive(Default)]
pub struct MemoryBackend {
    objects: Mutex<HashMap<String, Bytes>>,
}

impl MemoryBackend {
    #[expect(clippy::expect_used)]
    fn objects(&self) -> std::sync::MutexGuard<'_, HashMap<String, Bytes>> {
        self.objects
            .lock()
            .expect("memory backend objects are never poisoned because no holder panics")
    }
}

#[async_trait]
impl ObjectBackend for MemoryBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        self.objects().insert(key.to_string(), bytes);
        Ok(())
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        let bytes = self
            .objects()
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
        let objects = self.objects();
        let bytes = objects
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
        self.objects().remove(key);
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl MemoryBackend {
    pub fn object(&self, key: &str) -> Option<Bytes> {
        self.objects().get(key).cloned()
    }

    pub fn contains_bytes(&self, needle: &[u8]) -> bool {
        let stored: Vec<Bytes> = self.objects().values().cloned().collect();
        stored
            .iter()
            .any(|bytes| bytes.windows(needle.len()).any(|window| window == needle))
    }

    pub fn object_count(&self) -> usize {
        self.objects().len()
    }
}
