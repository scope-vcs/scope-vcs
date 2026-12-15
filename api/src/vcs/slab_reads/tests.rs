use super::*;
use scope_domain::views::ZoneId;
use scope_postgres::db::NativeSlabObjectHint;
use scope_storage::{BackendError, FileBackend, MultipartUpload, RemoteReader, UploadedPart};
use scope_vcs::{FRAME_ENTRY_BYTES, FrameEntry, SealedSlab, SlabWriter, blob_id};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tracing_subscriber::fmt::MakeWriter;

fn incompressible_blob(seed: u8, len: usize) -> Vec<u8> {
    let mut state = u64::from(seed)
        .wrapping_add(1)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut bytes = Vec::with_capacity(len);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let chunk = state.to_le_bytes();
        let take = (len - bytes.len()).min(chunk.len());
        bytes.extend_from_slice(&chunk[..take]);
    }
    bytes
}

struct CountingBackend {
    inner: Arc<dyn ObjectBackend>,
    whole_reads: AtomicUsize,
    range_reads: AtomicUsize,
    range_delay: Duration,
}

impl CountingBackend {
    fn new(inner: Arc<dyn ObjectBackend>, range_delay_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            inner,
            whole_reads: AtomicUsize::new(0),
            range_reads: AtomicUsize::new(0),
            range_delay: Duration::from_millis(range_delay_ms),
        })
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.whole_reads.load(Ordering::Relaxed),
            self.range_reads.load(Ordering::Relaxed),
        )
    }

    fn reset(&self) {
        self.whole_reads.store(0, Ordering::Relaxed);
        self.range_reads.store(0, Ordering::Relaxed);
    }
}

#[async_trait::async_trait]
impl ObjectBackend for CountingBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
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
        self.whole_reads.fetch_add(1, Ordering::Relaxed);
        self.inner.read(key).await
    }

    async fn read_range(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        self.range_reads.fetch_add(1, Ordering::Relaxed);
        if !self.range_delay.is_zero() {
            tokio::time::sleep(self.range_delay).await;
        }
        self.inner.read_range(key, range).await
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.inner.delete(key).await
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn take_text(&self) -> String {
        let mut guard = self.0.lock().unwrap();
        let bytes = std::mem::take(&mut *guard);
        String::from_utf8(bytes).unwrap()
    }
}

struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(self.0.clone())
    }
}

fn capturing_subscriber(buffer: LogBuffer) -> impl tracing::Subscriber {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_writer(buffer)
        .finish()
}

fn plain(ids: impl IntoIterator<Item = ObjectId>) -> Vec<WantedSlabObject> {
    ids.into_iter().map(WantedSlabObject::plain).collect()
}

fn direct_wanted(sealed: &SealedSlab, id: ObjectId, size_bytes: u64) -> WantedSlabObject {
    let location = sealed.locations[&id];
    let start = location.frame_index as usize * FRAME_ENTRY_BYTES;
    let frame = FrameEntry::decode(&sealed.frame_table[start..start + FRAME_ENTRY_BYTES]).unwrap();
    WantedSlabObject {
        object_id: id,
        size_bytes,
        direct: Some(NativeSlabObjectHint {
            key_version: sealed.key_version,
            wrapped_key: sealed.wrapped_key,
            frame_index: location.frame_index,
            offset_in_frame: location.offset_in_frame,
            frame,
        }),
    }
}

async fn seed_large_slab(
    state: &AppState,
    repo: Incarnation<'_>,
    key: &str,
    blob_count: u8,
) -> (SlabRef, Vec<ObjectId>, Vec<Vec<u8>>, Bytes) {
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut ids = Vec::new();
    let mut payloads = Vec::new();
    for seed in 0..blob_count {
        let bytes = incompressible_blob(seed, 256 * 1024);
        let id = blob_id(&bytes);
        ids.push(id);
        writer.append(id, &bytes).unwrap();
        payloads.push(bytes);
    }
    let sealed = writer.seal().unwrap();
    let total = sealed.bytes.len() as u64;
    assert!(total > SMALL_SLAB_WHOLE_BYTES);
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: key.into(),
        compressed_bytes: total,
    };
    let contents = Bytes::from(sealed.bytes);
    state
        .object_backend
        .put(&slab.object_key, contents.clone())
        .await
        .unwrap();
    (slab, ids, payloads, contents)
}

#[tokio::test]
async fn sparse_and_whole_reads_verify_slab_identity_membership_and_frames() {
    let mut state = AppState::test_state();
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let (slab, ids, payloads, contents) = seed_large_slab(&state, repo, "test", 5).await;
    let wrong = SlabRef {
        slab_id: "00".repeat(16),
        ..slab.clone()
    };

    let dir_key = DirectoryKey::new(repo, &slab);
    let mut sparse = SlabIo::new(&state, &slab);
    let one = sparse
        .read(
            &state,
            repo,
            &dir_key,
            vec![ids[0]],
            None,
            SlabReadMode::Standard,
        )
        .await
        .unwrap();
    assert_eq!(one, BTreeMap::from([(ids[0], payloads[0].clone())]));
    assert!(sparse.transferred < sparse.total);
    assert!(!sparse.directory_hit);
    assert_eq!(sparse.requests, 3);

    let mut cached = SlabIo::new(&state, &slab);
    let two = cached
        .read(
            &state,
            repo,
            &dir_key,
            ids[..2].to_vec(),
            None,
            SlabReadMode::Standard,
        )
        .await
        .unwrap();
    assert!(cached.directory_hit);
    assert_eq!(cached.frame_hits, 1);
    assert_eq!(cached.requests, 1);

    let mut frame_hit = SlabIo::new(&state, &slab);
    let two_again = frame_hit
        .read(
            &state,
            repo,
            &dir_key,
            ids[..2].to_vec(),
            None,
            SlabReadMode::Standard,
        )
        .await
        .unwrap();
    assert_eq!(two_again, two);
    assert_eq!(frame_hit.mode, "cache");
    assert_eq!(frame_hit.requests, 0);

    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::Enabled));
    let mut dense = SlabIo::new(&state, &slab);
    let all = dense
        .read(
            &state,
            repo,
            &dir_key,
            ids.clone(),
            None,
            SlabReadMode::Standard,
        )
        .await
        .unwrap();
    assert_eq!(dense.mode, "dense");
    let mut direct = SlabIo::new(&state, &slab);
    assert_eq!(
        direct.whole(&state, repo, ids.clone(), None).await.unwrap(),
        all
    );
    assert_eq!(direct.requests, 1);
    assert_eq!(
        two,
        all.into_iter()
            .filter(|(id, _)| ids[..2].contains(id))
            .collect()
    );

    for policy in [SlabRangeReadPolicy::Disabled, SlabRangeReadPolicy::Enabled] {
        state.slab_reads = Arc::new(SlabReads::new(policy));
        if policy == SlabRangeReadPolicy::Enabled {
            state.object_backend = Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap());
            state
                .object_backend
                .put(&slab.object_key, contents.clone())
                .await
                .unwrap();
        }
        assert_eq!(
            open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::Standard)
                .await
                .unwrap(),
            one
        );
        assert!(
            open_slab(
                &state,
                repo,
                &wrong,
                plain([ids[0]]),
                SlabReadMode::Standard
            )
            .await
            .is_err()
        );
        assert!(
            open_slab(
                &state,
                repo,
                &slab,
                plain([ids[0], blob_id(b"missing")]),
                SlabReadMode::Standard
            )
            .await
            .is_err()
        );
    }
    let mut corrupted = contents.to_vec();
    corrupted[SlabLayout::HEADER_LEN as usize] ^= 1;
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::Enabled));
    state
        .object_backend
        .put(&slab.object_key, corrupted.into())
        .await
        .unwrap();
    assert!(
        open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::Standard)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn small_slab_reads_whole_once_and_caches_sibling_frames() {
    let mut state = AppState::test_state();
    let counting = CountingBackend::new(
        Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap()),
        0,
    );
    state.object_backend = counting.clone();
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let first_bytes = incompressible_blob(10, 120 * 1024);
    let second_bytes = incompressible_blob(11, 120 * 1024);
    let first_id = blob_id(&first_bytes);
    let second_id = blob_id(&second_bytes);
    writer.append(first_id, &first_bytes).unwrap();
    writer.append(second_id, &second_bytes).unwrap();
    let sealed = writer.seal().unwrap();
    let total = sealed.bytes.len() as u64;
    assert!(total <= SMALL_SLAB_WHOLE_BYTES);
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "small".into(),
        compressed_bytes: total,
    };
    state
        .object_backend
        .put(&slab.object_key, Bytes::from(sealed.bytes))
        .await
        .unwrap();
    counting.reset();

    let dir_key = DirectoryKey::new(repo, &slab);
    let mut first = SlabIo::new(&state, &slab);
    let loaded = first
        .read(
            &state,
            repo,
            &dir_key,
            vec![first_id],
            None,
            SlabReadMode::WebFile,
        )
        .await
        .unwrap();
    assert_eq!(loaded, BTreeMap::from([(first_id, first_bytes)]));
    assert_eq!(first.mode, "small_whole");
    assert_eq!(counting.counts(), (1, 0));

    counting.reset();
    let mut second = SlabIo::new(&state, &slab);
    let sibling = second
        .read(
            &state,
            repo,
            &dir_key,
            vec![second_id],
            None,
            SlabReadMode::WebFile,
        )
        .await
        .unwrap();
    assert_eq!(sibling, BTreeMap::from([(second_id, second_bytes)]));
    assert_eq!(second.mode, "cache");
    assert!(second.directory_hit);
    assert_eq!(second.frame_hits, 1);
    assert_eq!(counting.counts(), (0, 0));
}

#[tokio::test]
async fn slab_reads_reject_length_mismatch_cold_and_on_warm_cache_hits() {
    let mut state = AppState::test_state();
    state.object_backend = Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap());
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let (slab, ids, payloads, _) = seed_large_slab(&state, repo, "len-check", 5).await;

    let wrong_size = SlabRef {
        compressed_bytes: slab.compressed_bytes + 1,
        ..slab.clone()
    };
    assert!(
        open_slab(
            &state,
            repo,
            &wrong_size,
            plain([ids[0]]),
            SlabReadMode::WebFile
        )
        .await
        .is_err()
    );

    let loaded = open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::WebFile)
        .await
        .unwrap();
    assert_eq!(loaded, BTreeMap::from([(ids[0], payloads[0].clone())]));

    assert!(
        open_slab(
            &state,
            repo,
            &wrong_size,
            plain([ids[0]]),
            SlabReadMode::WebFile
        )
        .await
        .is_err()
    );
    assert!(
        open_slab(
            &state,
            repo,
            &wrong_size,
            plain([ids[1]]),
            SlabReadMode::WebFile
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn policy_defaults_web_files_to_range_reads_respects_kill_switch_and_logs_metrics() {
    let mut state = AppState::test_state();
    let counting = CountingBackend::new(
        Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap()),
        0,
    );
    state.object_backend = counting.clone();
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let (slab, ids, payloads, _) = seed_large_slab(&state, repo, "policy", 5).await;
    counting.reset();

    let logs = LogBuffer::default();
    let subscriber = capturing_subscriber(logs.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let loaded = open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::WebFile)
        .await
        .unwrap();
    assert_eq!(loaded, BTreeMap::from([(ids[0], payloads[0].clone())]));
    assert_eq!(counting.counts(), (0, 3));
    let cold_log = logs.take_text();
    assert!(cold_log.contains("native VCS slab read"), "{cold_log}");
    assert!(cold_log.contains("mode=\"range\""), "{cold_log}");
    assert!(cold_log.contains("cache_hit=false"), "{cold_log}");
    assert!(cold_log.contains("directory_hit=false"), "{cold_log}");
    assert!(cold_log.contains("requests=3"), "{cold_log}");

    counting.reset();
    let cached = open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::WebFile)
        .await
        .unwrap();
    assert_eq!(cached, loaded);
    assert_eq!(counting.counts(), (0, 0));
    let hit_log = logs.take_text();
    assert!(hit_log.contains("mode=\"cache\""), "{hit_log}");
    assert!(hit_log.contains("cache_hit=true"), "{hit_log}");
    assert!(hit_log.contains("directory_hit=true"), "{hit_log}");
    assert!(hit_log.contains("frame_hits=1"), "{hit_log}");
    assert!(hit_log.contains("requests=0"), "{hit_log}");
    assert!(hit_log.contains("transferred_bytes=0"), "{hit_log}");

    counting.reset();
    let standard = open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::Standard)
        .await
        .unwrap();
    assert_eq!(standard, loaded);
    assert_eq!(counting.counts(), (1, 0));

    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::Disabled));
    counting.reset();
    let disabled = open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::WebFile)
        .await
        .unwrap();
    assert_eq!(disabled, loaded);
    assert_eq!(counting.counts(), (1, 0));
}

#[tokio::test]
async fn concurrent_cold_slab_reads_coalesce_directory_load() {
    let mut state = AppState::test_state();
    let counting = CountingBackend::new(
        Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap()),
        20,
    );
    state.object_backend = counting.clone();
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::Enabled));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let (slab, ids, payloads, _) = seed_large_slab(&state, repo, "coalesce", 5).await;
    counting.reset();

    let (first, second) = tokio::try_join!(
        open_slab(&state, repo, &slab, plain([ids[0]]), SlabReadMode::Standard),
        open_slab(&state, repo, &slab, plain([ids[1]]), SlabReadMode::Standard),
    )
    .unwrap();
    assert_eq!(first, BTreeMap::from([(ids[0], payloads[0].clone())]));
    assert_eq!(second, BTreeMap::from([(ids[1], payloads[1].clone())]));
    assert_eq!(counting.counts(), (0, 4));
}

#[tokio::test]
async fn direct_metadata_reads_large_slab_in_one_range_get_caches_frame_and_falls_back_on_stale_hints()
 {
    let mut state = AppState::test_state();
    let counting = CountingBackend::new(
        Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap()),
        0,
    );
    state.object_backend = counting.clone();
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let first_bytes = incompressible_blob(20, 64 * 1024);
    let sibling_bytes = incompressible_blob(21, 64 * 1024);
    let first_id = blob_id(&first_bytes);
    let sibling_id = blob_id(&sibling_bytes);
    writer.append(first_id, &first_bytes).unwrap();
    writer.append(sibling_id, &sibling_bytes).unwrap();
    for seed in 22_u8..26 {
        let payload = incompressible_blob(seed, 256 * 1024);
        writer.append(blob_id(&payload), &payload).unwrap();
    }
    let sealed = writer.seal().unwrap();
    let total = sealed.bytes.len() as u64;
    assert!(total > SMALL_SLAB_WHOLE_BYTES);
    assert_eq!(
        sealed.locations[&first_id].frame_index,
        sealed.locations[&sibling_id].frame_index
    );
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "direct-large".into(),
        compressed_bytes: total,
    };
    let contents = Bytes::from(sealed.bytes.clone());
    state
        .object_backend
        .put(&slab.object_key, contents.clone())
        .await
        .unwrap();

    let first_wanted = direct_wanted(&sealed, first_id, first_bytes.len() as u64);
    let sibling_wanted = direct_wanted(&sealed, sibling_id, sibling_bytes.len() as u64);

    let logs = LogBuffer::default();
    let subscriber = capturing_subscriber(logs.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    counting.reset();
    let loaded = open_slab(
        &state,
        repo,
        &slab,
        vec![first_wanted.clone()],
        SlabReadMode::WebFile,
    )
    .await
    .unwrap();
    assert_eq!(loaded, BTreeMap::from([(first_id, first_bytes.clone())]));
    assert_eq!(counting.counts(), (0, 1));
    let cold_log = logs.take_text();
    assert!(cold_log.contains("mode=\"direct_range\""), "{cold_log}");
    assert!(cold_log.contains("cache_hit=false"), "{cold_log}");
    assert!(cold_log.contains("directory_hit=false"), "{cold_log}");
    assert!(cold_log.contains("requests=1"), "{cold_log}");

    counting.reset();
    let sibling = open_slab(
        &state,
        repo,
        &slab,
        vec![sibling_wanted.clone()],
        SlabReadMode::WebFile,
    )
    .await
    .unwrap();
    assert_eq!(sibling, BTreeMap::from([(sibling_id, sibling_bytes)]));
    assert_eq!(counting.counts(), (0, 0));
    let hit_log = logs.take_text();
    assert!(hit_log.contains("mode=\"cache\""), "{hit_log}");
    assert!(hit_log.contains("cache_hit=true"), "{hit_log}");
    assert!(hit_log.contains("directory_hit=false"), "{hit_log}");
    assert!(hit_log.contains("frame_hits=1"), "{hit_log}");
    assert!(hit_log.contains("requests=0"), "{hit_log}");

    let wrong_size = SlabRef {
        compressed_bytes: slab.compressed_bytes + 1,
        ..slab.clone()
    };
    assert!(
        open_slab(
            &state,
            repo,
            &wrong_size,
            vec![first_wanted.clone()],
            SlabReadMode::WebFile
        )
        .await
        .is_err()
    );

    counting.reset();
    let standard = open_slab(
        &state,
        repo,
        &slab,
        vec![first_wanted.clone()],
        SlabReadMode::Standard,
    )
    .await
    .unwrap();
    assert_eq!(standard, loaded);
    assert_eq!(counting.counts(), (1, 0));

    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::Disabled));
    counting.reset();
    let disabled = open_slab(
        &state,
        repo,
        &slab,
        vec![first_wanted.clone()],
        SlabReadMode::WebFile,
    )
    .await
    .unwrap();
    assert_eq!(disabled, loaded);
    assert_eq!(counting.counts(), (1, 0));

    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    let mut stale_hint = first_wanted.clone();
    stale_hint.direct.as_mut().unwrap().wrapped_key[0] ^= 1;
    counting.reset();
    let recovered = open_slab(&state, repo, &slab, vec![stale_hint], SlabReadMode::WebFile)
        .await
        .unwrap();
    assert_eq!(recovered, loaded);
    assert_eq!(counting.counts().0, 0);
    assert!(counting.counts().1 >= 3, "{:?}", counting.counts());
    let fallback_log = logs.take_text();
    assert!(
        fallback_log.contains("falling back to slab directory"),
        "{fallback_log}"
    );
    assert!(fallback_log.contains("mode=\"range\""), "{fallback_log}");

    let mut corrupted = contents.to_vec();
    corrupted[SlabLayout::HEADER_LEN as usize] ^= 1;
    state
        .object_backend
        .put(&slab.object_key, corrupted.into())
        .await
        .unwrap();
    state.slab_reads = Arc::new(SlabReads::new(SlabRangeReadPolicy::WebDefault));
    assert!(
        open_slab(
            &state,
            repo,
            &slab,
            vec![first_wanted],
            SlabReadMode::WebFile
        )
        .await
        .is_err()
    );
}
