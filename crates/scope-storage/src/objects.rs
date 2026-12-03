mod error;
mod source_blobs;

pub use error::{ObjectStoreError, ObjectStoreErrorKind, ensure_object_size, object_too_large};
pub use source_blobs::{
    content_object_for_bytes, delete_source_blobs, object_key, put_source_blob, source_blob_bytes,
    write_source_blob_to,
};

use crate::{
    EncryptionKey, GitStorageError, ObjectBackend, RemoteReader,
    envelope::{DecryptedFrame, EnvelopeReader, EnvelopeScope, crypto_task, seal},
};
use async_trait::async_trait;
use bytes::Bytes;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const OBJECT_FRAME_BYTES: usize = 1024 * 1024;

#[async_trait]
pub trait ObjectStore: Send + Sync {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ObjectStoreError>;

    async fn read_to(
        &self,
        key: &str,
        max_bytes: u64,
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<u64, ObjectStoreError>;

    async fn delete(&self, key: &str) -> Result<(), ObjectStoreError>;

    async fn readiness_check(&self) -> Result<(), ObjectStoreError> {
        Ok(())
    }
}

pub async fn read_bounded(
    store: &dyn ObjectStore,
    key: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ObjectStoreError> {
    let mut bytes = Vec::new();
    store.read_to(key, max_bytes as u64, &mut bytes).await?;
    Ok(bytes)
}

#[derive(Clone)]
pub struct EncryptedObjectStore {
    backend: Arc<dyn ObjectBackend>,
    key: EncryptionKey,
}

impl EncryptedObjectStore {
    pub fn new(backend: Arc<dyn ObjectBackend>, key: EncryptionKey) -> Self {
        Self { backend, key }
    }

    pub async fn open_frames(&self, key: &str) -> Result<ObjectFrames, ObjectStoreError> {
        let mut source = self.backend.read(key).await?;
        let envelope =
            EnvelopeReader::read_header(&mut source, &self.key, EnvelopeScope::object(key))
                .await
                .map_err(|error| envelope_error(key, error))?;
        Ok(ObjectFrames {
            key: key.to_owned(),
            source,
            envelope,
        })
    }
}

pub struct ObjectFrames {
    key: String,
    source: RemoteReader,
    envelope: EnvelopeReader,
}

impl ObjectFrames {
    pub async fn next_frame(&mut self) -> Result<Option<Vec<u8>>, ObjectStoreError> {
        match self
            .envelope
            .next(&mut self.source)
            .await
            .map_err(|error| envelope_error(&self.key, error))?
        {
            DecryptedFrame::Data(frame) => Ok(Some(frame)),
            DecryptedFrame::Final => {
                ensure_stream_ended(&mut self.source, &self.key).await?;
                Ok(None)
            }
        }
    }
}

#[async_trait]
impl ObjectStore for EncryptedObjectStore {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), ObjectStoreError> {
        let encryption_key = self.key.clone();
        let scope = EnvelopeScope::object(key);
        let envelope = crypto_task(bytes.len(), move || {
            seal(&encryption_key, scope, OBJECT_FRAME_BYTES, bytes)
        })
        .await
        .map_err(|error| envelope_error(key, error))?;
        Ok(self.backend.put(key, Bytes::from(envelope)).await?)
    }

    async fn read_to(
        &self,
        key: &str,
        max_bytes: u64,
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<u64, ObjectStoreError> {
        let mut frames = self.open_frames(key).await?;
        let mut total = 0_u64;
        while let Some(frame) = frames.next_frame().await? {
            total = total.saturating_add(frame.len() as u64);
            if total > max_bytes {
                return Err(object_too_large(
                    "read",
                    key,
                    usize::try_from(total).unwrap_or(usize::MAX),
                    usize::try_from(max_bytes).unwrap_or(usize::MAX),
                ));
            }
            output.write_all(&frame).await.map_err(output_error)?;
        }
        output.flush().await.map_err(output_error)?;
        Ok(total)
    }

    async fn delete(&self, key: &str) -> Result<(), ObjectStoreError> {
        Ok(self.backend.delete(key).await?)
    }

    async fn readiness_check(&self) -> Result<(), ObjectStoreError> {
        Ok(self.backend.readiness_check().await?)
    }
}

async fn ensure_stream_ended(
    source: &mut (dyn AsyncRead + Send + Unpin),
    key: &str,
) -> Result<(), ObjectStoreError> {
    let mut trailing = [0_u8; 1];
    let read = source.read(&mut trailing).await.map_err(|error| {
        ObjectStoreError::service_unavailable(format!("reading {key}: {error}"))
    })?;
    if read != 0 {
        return Err(ObjectStoreError::integrity(format!(
            "object {key} has data after its final frame"
        )));
    }
    Ok(())
}

fn envelope_error(key: &str, error: GitStorageError) -> ObjectStoreError {
    match error {
        GitStorageError::Backend(error) => error.into(),
        GitStorageError::InvalidEnvelope(message) => {
            ObjectStoreError::integrity(format!("object {key} failed verification: {message}"))
        }
        error @ GitStorageError::InvalidConfiguration(_)
        | error @ GitStorageError::Input(_)
        | error @ GitStorageError::PlaintextLimitExceeded { .. }
        | error @ GitStorageError::Cancelled
        | error @ GitStorageError::RemoteCleanupTimedOut { .. }
        | error @ GitStorageError::Local(_)
        | error @ GitStorageError::Encryption
        | error @ GitStorageError::Output(_)
        | error @ GitStorageError::VerifiedPackHydration(_)
        | error @ GitStorageError::ChecksumMismatch { .. }
        | error @ GitStorageError::SizeMismatch { .. }
        | error @ GitStorageError::IncompleteIngest
        | error @ GitStorageError::Task(_) => {
            ObjectStoreError::internal(format!("object {key}: {error}"))
        }
    }
}

fn output_error(error: std::io::Error) -> ObjectStoreError {
    ObjectStoreError::internal(format!("writing object output failed: {error}"))
}

#[cfg(test)]
mod tests;
