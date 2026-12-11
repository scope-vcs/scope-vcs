use crate::error::BackendError;
use async_trait::async_trait;
use bytes::Bytes;
use std::{ops::Range, pin::Pin};
use tokio::io::AsyncRead;

pub type RemoteReader = Pin<Box<dyn AsyncRead + Send>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartUpload {
    pub key: String,
    pub upload_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadedPart {
    pub part_number: i32,
    pub etag: String,
}

pub struct ObjectRange {
    pub bytes: Bytes,
    pub total_bytes: u64,
}

pub(crate) fn range_len(range: &Range<u64>) -> Result<usize, BackendError> {
    range
        .end
        .checked_sub(range.start)
        .filter(|len| (1..=256 * 1024 * 1024).contains(len))
        .map(|len| len as usize)
        .ok_or_else(|| BackendError::new("invalid object byte range"))
}

#[async_trait]
pub trait ObjectBackend: Send + Sync + 'static {
    fn minimum_part_bytes(&self) -> usize {
        1
    }

    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError>;

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError>;

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError>;

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError>;

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError>;

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError>;

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError>;

    async fn read_range(
        &self,
        _key: &str,
        _range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        Ok(None)
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError>;

    async fn readiness_check(&self) -> Result<(), BackendError> {
        Ok(())
    }
}
