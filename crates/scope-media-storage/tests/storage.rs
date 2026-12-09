#![expect(clippy::unwrap_used)]
#![expect(clippy::expect_used)]

mod support;

use async_trait::async_trait;
use bytes::Bytes;
use scope_media_storage::{
    MAX_CHUNK_BYTES, MediaStorage, MediaStorageErrorKind, WriteAttempt, seal_parts,
};
use scope_storage::{
    BackendError, MemoryBackend, MultipartUpload, ObjectBackend, RemoteReader, UploadedPart,
};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, DuplexStream};
use tokio_stream::StreamExt;

#[tokio::test]
async fn encrypted_chunks_support_verified_ranges_across_boundaries() {
    let raw = Arc::new(MemoryBackend::default());
    let storage = MediaStorage::encrypted(raw.clone(), [7; 32], 2).unwrap();
    let attempt = WriteAttempt::new("att_1", "original", "upload_1").unwrap();
    let mut plaintext = vec![0x41; MAX_CHUNK_BYTES];
    plaintext.extend_from_slice(b"second chunk");
    let digest = hex::encode(Sha256::digest(&plaintext));
    let first = storage
        .plan_part(&attempt, 1, &plaintext[..MAX_CHUNK_BYTES])
        .unwrap();
    storage
        .write_part(&first, plaintext[..MAX_CHUNK_BYTES].to_vec())
        .await
        .unwrap();
    let second = storage
        .plan_part(&attempt, 2, &plaintext[MAX_CHUNK_BYTES..])
        .unwrap();
    storage
        .write_part(&second, plaintext[MAX_CHUNK_BYTES..].to_vec())
        .await
        .unwrap();

    assert!(!raw.contains_bytes(&plaintext[..MAX_CHUNK_BYTES]));
    let object = seal_parts(
        "video/mp4",
        plaintext.len() as u64,
        &digest,
        vec![first, second],
    )
    .unwrap();
    assert_eq!(object.chunks[0].plaintext_offset, 0);
    assert_eq!(object.chunks[1].plaintext_offset, MAX_CHUNK_BYTES as u64);

    let start = MAX_CHUNK_BYTES as u64 - 3;
    let mut stream = storage.read_range(&object, start..=start + 8).unwrap();
    let mut received = Vec::new();
    while let Some(bytes) = stream.next().await {
        received.extend_from_slice(&bytes.unwrap());
    }
    assert_eq!(received, &plaintext[start as usize..start as usize + 9]);
}

#[tokio::test]
async fn reads_fail_when_stored_bytes_disagree_with_the_manifest_digests() {
    let storage = MediaStorage::encrypted(Arc::new(MemoryBackend::default()), [17; 32], 2).unwrap();
    let attempt = WriteAttempt::new("att_5", "original", "lease_5").unwrap();
    let plaintext = b"manifest digest".to_vec();
    let object = support::store_bytes(&storage, &attempt, &plaintext).await;

    let mut wrong_chunk = object.clone();
    wrong_chunk.chunks[0].sha256 = hex::encode(Sha256::digest(b"other"));
    let mut stream = storage
        .read_range(&wrong_chunk, 0..=plaintext.len() as u64 - 1)
        .unwrap();
    let mut failure = None;
    while let Some(item) = stream.next().await {
        if let Err(error) = item {
            failure = Some(error.kind);
        }
    }
    assert_eq!(failure, Some(MediaStorageErrorKind::Integrity));

    let mut wrong_object = object;
    wrong_object.sha256 = hex::encode(Sha256::digest(b"other"));
    let error = storage
        .download_to_writer(&wrong_object, &mut tokio::io::sink())
        .await
        .unwrap_err();
    assert_eq!(error.kind, MediaStorageErrorKind::Integrity);
}

#[tokio::test(start_paused = true)]
async fn returned_frames_hold_the_read_budget_until_their_bytes_are_released() {
    let storage = MediaStorage::encrypted(Arc::new(MemoryBackend::default()), [31; 32], 2).unwrap();
    let attempt = WriteAttempt::new("att_9", "original", "lease_9").unwrap();
    let plaintext = vec![0x45; MAX_CHUNK_BYTES + 1];
    let object = support::store_bytes(&storage, &attempt, &plaintext).await;
    let mut stream = storage
        .read_range(&object, 0..=MAX_CHUNK_BYTES as u64)
        .unwrap();
    let mut retained = Vec::new();
    for _ in 0..8 {
        retained.push(stream.next().await.unwrap().unwrap());
    }
    assert!(
        tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .is_err()
    );
    retained.clear();
    assert_eq!(stream.next().await.unwrap().unwrap().as_ref(), b"E");
    assert!(stream.next().await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_work_never_exceeds_configured_slots() {
    let tracker = Arc::new(TrackingBackend::default());
    let storage = MediaStorage::encrypted(tracker.clone(), [13; 32], 2).unwrap();
    let mut tasks = Vec::new();
    for index in 1..=6 {
        let storage = storage.clone();
        tasks.push(tokio::spawn(async move {
            let attempt = WriteAttempt::new("att_4", "original", format!("try_{index}"))?;
            let bytes = vec![index as u8];
            let part = storage.plan_part(&attempt, 1, &bytes)?;
            storage.write_part(&part, bytes).await
        }));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(tracker.high_water.load(Ordering::SeqCst), 2);
}

#[derive(Default)]
struct TrackingBackend {
    inner: MemoryBackend,
    active: AtomicUsize,
    high_water: AtomicUsize,
    stall_puts: AtomicBool,
    stall_before_final_byte: AtomicBool,
    stalled_writers: Mutex<Vec<DuplexStream>>,
}

#[async_trait]
impl ObjectBackend for TrackingBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        if self.stall_puts.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.high_water.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(30)).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        self.inner.put(key, bytes).await
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        self.inner.begin(key).await
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError> {
        self.inner.upload_part(upload, part_number, bytes).await
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        self.inner.complete(upload, parts).await
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.inner.abort(upload).await
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        self.inner.abort_incomplete(key).await
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        if self.stall_before_final_byte.load(Ordering::SeqCst) {
            let stored = self.inner.object(key).expect("stored object");
            let (writer, never_written) = tokio::io::duplex(1);
            self.stalled_writers.lock().unwrap().push(writer);
            let prefix = std::io::Cursor::new(stored.slice(..stored.len() - 1));
            return Ok(Box::pin(prefix.chain(never_written)));
        }
        self.inner.read(key).await
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.inner.delete(key).await
    }
}
