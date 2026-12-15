use super::warm::{WARM_COOLDOWN, plan_directory_targets};
use super::*;
use async_trait::async_trait;
use scope_domain::views::ZoneId;
use scope_storage::{
    BackendError, FileBackend, MemoryBackend, MultipartUpload, RemoteReader, UploadedPart,
};
use scope_vcs::{SlabWriter, blob_id};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::sync::Barrier;

const LARGE_TEST_SLAB_BYTES: usize = 2 * 1024 * 1024;

struct RangeBarrierBackend {
    inner: MemoryBackend,
    range_calls: AtomicUsize,
    gate_call: AtomicUsize,
    gate: Arc<Barrier>,
}

#[async_trait]
impl ObjectBackend for RangeBarrierBackend {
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
        self.inner.read(key).await
    }
    async fn read_range(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<Option<ObjectRange>, BackendError> {
        let n = self.range_calls.fetch_add(1, Ordering::SeqCst);
        if n == self.gate_call.load(Ordering::SeqCst) {
            self.gate.wait().await;
        }
        self.inner.read_range(key, range).await
    }
    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.inner.delete(key).await
    }
    async fn readiness_check(&self) -> Result<(), BackendError> {
        self.inner.readiness_check().await
    }
}

#[tokio::test]
async fn sparse_and_whole_reads_verify_slab_identity_membership_and_frames() {
    let mut state = AppState::test_state();
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut ids = Vec::new();
    for seed in 0..5 {
        let bytes = vec![seed; 256 * 1024];
        let id = blob_id(&bytes);
        ids.push(id);
        writer.append(id, &bytes).unwrap();
    }
    let mut large = vec![0; LARGE_TEST_SLAB_BYTES];
    getrandom::fill(&mut large).unwrap();
    let id = blob_id(&large);
    writer.append(id, &large).unwrap();
    ids.push(id);
    let sealed = writer.seal().unwrap();
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "test".into(),
        compressed_bytes: sealed.bytes.len() as u64,
    };
    let wrong = SlabRef {
        slab_id: "00".repeat(16),
        ..slab.clone()
    };
    let contents = Bytes::from(sealed.bytes);
    state
        .object_backend
        .put(&slab.object_key, contents.clone())
        .await
        .unwrap();

    let mut sparse = SlabIo::new(&state, &slab);
    let one = sparse
        .read(&state, repo, vec![ids[0]], false)
        .await
        .unwrap();
    assert_eq!(one, BTreeMap::from([(ids[0], vec![0; 256 * 1024])]));
    assert_eq!(sparse.requests, 3);
    assert!(sparse.transferred < sparse.total / 8);
    let mut cached = SlabIo::new(&state, &slab);
    let two = cached
        .read(&state, repo, ids[..2].to_vec(), false)
        .await
        .unwrap();
    assert!(cached.cache_hit);
    assert_eq!(cached.requests, 1, "one contiguous frame range");
    let mut dense = SlabIo::new(&state, &slab);
    let all = dense.read(&state, repo, ids.clone(), false).await.unwrap();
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

    for enabled in [false, true] {
        state.slab_reads = Arc::new(SlabReads::new(Some(enabled)));
        if enabled {
            state.object_backend = Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap());
            state
                .object_backend
                .put(&slab.object_key, contents.clone())
                .await
                .unwrap();
        }
        assert_eq!(
            open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Objects)
                .await
                .unwrap(),
            one
        );
        assert!(
            open_slab(&state, repo, &wrong, vec![ids[0]], SlabRead::Objects)
                .await
                .is_err()
        );
        assert!(
            open_slab(
                &state,
                repo,
                &slab,
                vec![ids[0], blob_id(b"missing")],
                SlabRead::Objects
            )
            .await
            .is_err()
        );
    }
    state.slab_reads = Arc::new(SlabReads::new(Some(false)));
    let first = open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Web)
        .await
        .unwrap();
    assert_eq!(first, one);
    state.object_backend.delete(&slab.object_key).await.unwrap();
    let next = open_slab(&state, repo, &slab, vec![ids[1]], SlabRead::Web)
        .await
        .unwrap();
    assert_eq!(next[&ids[1]], vec![1; 256 * 1024]);
    let other = Incarnation {
        incarnation_id: "new",
        ..repo
    };
    assert!(
        open_slab(&state, other, &slab, vec![ids[0]], SlabRead::Web)
            .await
            .is_err()
    );
    assert!(
        open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Whole)
            .await
            .is_err()
    );

    state.slab_reads = Arc::new(SlabReads::new(Some(true)));
    let mut corrupted = contents.to_vec();
    corrupted[SlabLayout::HEADER_LEN as usize] ^= 1;
    state
        .object_backend
        .put(&slab.object_key, corrupted.into())
        .await
        .unwrap();
    assert!(
        open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Objects)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn web_range_reads_cache_frames_reuse_tail_probe_and_preserve_isolation() {
    let mut state = AppState::test_state();
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let first_a = b"alpha-file-in-frame-0".to_vec();
    let first_b = b"beta-sibling-in-frame-0".to_vec();
    let id_a = blob_id(&first_a);
    let id_b = blob_id(&first_b);
    writer.append(id_a, &first_a).unwrap();
    writer.append(id_b, &first_b).unwrap();
    let pad = vec![3_u8; 256 * 1024];
    writer.append(blob_id(&pad), &pad).unwrap();
    let mut large = vec![0_u8; LARGE_TEST_SLAB_BYTES];
    getrandom::fill(&mut large).unwrap();
    writer.append(blob_id(&large), &large).unwrap();
    let tail_blob = b"last-frame-within-tail-probe".to_vec();
    let id_tail = blob_id(&tail_blob);
    writer.append(id_tail, &tail_blob).unwrap();
    let sealed = writer.seal().unwrap();
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "range-cache-test".into(),
        compressed_bytes: sealed.bytes.len() as u64,
    };
    state
        .object_backend
        .put(&slab.object_key, Bytes::from(sealed.bytes.clone()))
        .await
        .unwrap();

    let mut damaged = sealed.bytes.clone();
    damaged[SlabLayout::HEADER_LEN as usize] ^= 1;
    let mut tail_read = SlabIo::new(&state, &slab);
    let got_tail = tail_read
        .read(&state, repo, vec![id_tail], true)
        .await
        .unwrap();
    assert_eq!(got_tail[&id_tail], tail_blob);
    assert_eq!(
        tail_read.requests, 2,
        "header + tail probe served the final frame"
    );

    state
        .object_backend
        .put(&slab.object_key, damaged.into())
        .await
        .unwrap();
    let mut corrupt = SlabIo::new(&state, &slab);
    assert!(corrupt.read(&state, repo, vec![id_a], true).await.is_err());
    state
        .object_backend
        .put(&slab.object_key, sealed.bytes.into())
        .await
        .unwrap();
    let mut frame0_miss = SlabIo::new(&state, &slab);
    let got_a = frame0_miss
        .read(&state, repo, vec![id_a], true)
        .await
        .unwrap();
    assert_eq!(got_a[&id_a], first_a);
    assert!(frame0_miss.cache_hit);
    assert_eq!(frame0_miss.requests, 1);

    state.object_backend.delete(&slab.object_key).await.unwrap();
    let mut sibling_hit = SlabIo::new(&state, &slab);
    let got_b = sibling_hit
        .read(&state, repo, vec![id_b], true)
        .await
        .unwrap();
    assert_eq!(got_b[&id_b], first_b);
    assert_eq!(sibling_hit.requests, 0);

    let other = Incarnation {
        incarnation_id: "other-inc",
        ..repo
    };
    assert!(
        open_slab(&state, other, &slab, vec![id_b], SlabRead::Web)
            .await
            .is_err()
    );
    assert!(
        open_slab(&state, repo, &slab, vec![id_b], SlabRead::Objects)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn concurrent_cold_directory_reads_coalesce_backend_requests() {
    let mut state = AppState::test_state();
    let gate = Arc::new(Barrier::new(2));
    let backend = Arc::new(RangeBarrierBackend {
        inner: MemoryBackend::default(),
        range_calls: AtomicUsize::new(0),
        gate_call: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });
    state.object_backend = backend.clone();
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));

    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut large = vec![0_u8; LARGE_TEST_SLAB_BYTES];
    getrandom::fill(&mut large).unwrap();
    let id = blob_id(&large);
    writer.append(id, &large).unwrap();
    let sealed = writer.seal().unwrap();
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "coalesce-test".into(),
        compressed_bytes: sealed.bytes.len() as u64,
    };
    backend
        .put(&slab.object_key, Bytes::from(sealed.bytes))
        .await
        .unwrap();

    let key = CacheKey::new(repo, &slab);
    let mut leader = SlabIo::new(&state, &slab);
    let mut follower = SlabIo::new(&state, &slab);
    let first = leader.load_directory(&state, repo, &key);
    let second = follower.load_directory(&state, repo, &key);
    tokio::pin!(first, second);
    assert!(futures_util::poll!(&mut first).is_pending());
    assert!(futures_util::poll!(&mut second).is_pending());
    gate.wait().await;
    first.await.unwrap();
    second.await.unwrap();
    assert_eq!(backend.range_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn medium_and_large_slabs_stay_sparse_without_whole_promotion_and_bound_directory_warm() {
    let reads = SlabReads::new(Some(true));
    let disabled = SlabReads::new(Some(false));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let make_slab = |id: &str, bytes: u64| SlabRef {
        zone: zone.clone(),
        slab_id: id.into(),
        object_key: format!("k-{id}"),
        compressed_bytes: bytes,
    };
    let small = make_slab("small", 384 * 1024);
    let edge = make_slab("edge", WEB_RANGE_THRESHOLD);
    let med1 = make_slab("med1", 1024 * 1024);
    let med2 = make_slab("med2", 2 * 1024 * 1024);
    let big1 = make_slab("big1", 6 * 1024 * 1024);
    let big2 = make_slab("big2", 5 * 1024 * 1024);
    let big3 = make_slab("big3", 4 * 1024 * 1024);
    let big4 = make_slab("big4", 3 * 1024 * 1024);
    assert!(!reads.use_web_ranges(&small));
    assert!(!reads.use_web_ranges(&edge));
    assert!(reads.use_web_ranges(&med1));
    assert!(reads.use_web_ranges(&med2));
    assert!(reads.use_web_ranges(&big1));
    assert_eq!(directory_probe_bytes(med1.compressed_bytes), 64 * 1024);
    assert_eq!(directory_probe_bytes(med2.compressed_bytes), 64 * 1024);
    assert_eq!(directory_probe_bytes(big1.compressed_bytes), 128 * 1024);
    assert!(plan_directory_targets(&disabled, repo, vec![big1.clone(), med1.clone()]).is_empty());
    assert_eq!(
        plan_directory_targets(
            &reads,
            repo,
            vec![
                small,
                edge,
                big1.clone(),
                big2.clone(),
                big3.clone(),
                big4.clone(),
                med2,
                med1,
            ]
        ),
        vec![
            (big1.clone(), CacheKey::new(repo, &big1)),
            (big2.clone(), CacheKey::new(repo, &big2)),
            (big3.clone(), CacheKey::new(repo, &big3)),
            (big4.clone(), CacheKey::new(repo, &big4)),
        ]
    );

    let now = Instant::now();
    let warm_key = WarmKey {
        repo_id: "repo".into(),
        incarnation_id: "inc".into(),
        zone_heads: vec![(zone.clone(), 1)],
    };
    assert!(reads.claim_warm(warm_key.clone(), now));
    assert!(!reads.claim_warm(warm_key.clone(), now + Duration::from_secs(5)));
    assert!(reads.claim_warm(warm_key, now + WARM_COOLDOWN));

    let mut state = AppState::test_state();
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut frame_ids = Vec::new();
    for frame in 0..4_u8 {
        let mut payload = vec![frame; 260 * 1024];
        getrandom::fill(&mut payload[..240 * 1024]).unwrap();
        let id = blob_id(&payload);
        writer.append(id, &payload).unwrap();
        frame_ids.push((id, payload));
    }
    let sealed = writer.seal().unwrap();
    let slab_len = sealed.bytes.len() as u64;
    assert!(slab_len > WEB_RANGE_THRESHOLD && slab_len <= MEDIUM_INDEX_PROBE_MAX_SLAB_BYTES);
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "medium-sparse-test".into(),
        compressed_bytes: slab_len,
    };
    state
        .object_backend
        .put(&slab.object_key, Bytes::from(sealed.bytes))
        .await
        .unwrap();

    let key = CacheKey::new(repo, &slab);
    let mut first = SlabIo::new(&state, &slab);
    let got0 = first
        .read_web(&state, repo, vec![frame_ids[0].0])
        .await
        .unwrap();
    assert_eq!(got0[&frame_ids[0].0], frame_ids[0].1);
    assert_eq!(first.mode, "range");
    assert_eq!(first.requests, 3, "header + 64 KiB tail probe + frame 0");
    assert!(
        first.transferred < slab_len / 2,
        "1 MiB cold read must stay sparse, got {} of {} bytes",
        first.transferred,
        slab_len
    );

    let mut second = SlabIo::new(&state, &slab);
    let got1 = second
        .read_web(&state, repo, vec![frame_ids[1].0])
        .await
        .unwrap();
    assert_eq!(got1[&frame_ids[1].0], frame_ids[1].1);
    assert_eq!(second.mode, "range");
    assert_eq!(second.requests, 1, "directory cached; only frame 1 fetched");

    let mut third = SlabIo::new(&state, &slab);
    let got2 = third
        .read_web(&state, repo, vec![frame_ids[2].0])
        .await
        .unwrap();
    assert_eq!(got2[&frame_ids[2].0], frame_ids[2].1);
    assert_eq!(third.requests, 1);

    assert!(
        !state
            .slab_reads
            .web_bytes
            .contains(&WebBytesKey::Whole(key)),
        "repeated frame misses must never promote a slab to a whole download"
    );
}

#[tokio::test]
async fn concurrent_cold_frame_reads_coalesce_backend_requests_and_reject_corrupt_frames() {
    let mut state = AppState::test_state();
    let gate = Arc::new(Barrier::new(2));
    let backend = Arc::new(RangeBarrierBackend {
        inner: MemoryBackend::default(),
        range_calls: AtomicUsize::new(0),
        gate_call: AtomicUsize::new(usize::MAX),
        gate: Arc::clone(&gate),
    });
    state.object_backend = backend.clone();
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));

    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let sibling_a = b"sibling-alpha-in-frame-0".to_vec();
    let sibling_b = b"sibling-beta-in-frame-0".to_vec();
    let id_a = blob_id(&sibling_a);
    let id_b = blob_id(&sibling_b);
    writer.append(id_a, &sibling_a).unwrap();
    writer.append(id_b, &sibling_b).unwrap();
    let mut pad1 = vec![0_u8; 300 * 1024];
    getrandom::fill(&mut pad1).unwrap();
    writer.append(blob_id(&pad1), &pad1).unwrap();
    let mut pad2 = vec![0_u8; 300 * 1024];
    getrandom::fill(&mut pad2).unwrap();
    let id_pad2 = blob_id(&pad2);
    writer.append(id_pad2, &pad2).unwrap();
    let mut pad3 = vec![0_u8; 300 * 1024];
    getrandom::fill(&mut pad3).unwrap();
    writer.append(blob_id(&pad3), &pad3).unwrap();
    let sealed = writer.seal().unwrap();
    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "frame-coalesce-test".into(),
        compressed_bytes: sealed.bytes.len() as u64,
    };
    backend
        .put(&slab.object_key, Bytes::from(sealed.bytes.clone()))
        .await
        .unwrap();

    let key = CacheKey::new(repo, &slab);
    let mut dir_io = SlabIo::new(&state, &slab);
    dir_io.load_directory(&state, repo, &key).await.unwrap();
    let calls_after_dir = backend.range_calls.load(Ordering::SeqCst);
    backend.gate_call.store(calls_after_dir, Ordering::SeqCst);

    let mut leader = SlabIo::new(&state, &slab);
    let mut follower = SlabIo::new(&state, &slab);
    {
        let first = leader.read(&state, repo, vec![id_a], true);
        let second = follower.read(&state, repo, vec![id_b], true);
        tokio::pin!(first, second);
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut second).is_pending());
        gate.wait().await;
        assert_eq!(first.await.unwrap()[&id_a], sibling_a);
        assert_eq!(second.await.unwrap()[&id_b], sibling_b);
    }
    assert_eq!(leader.requests, 1);
    assert_eq!(follower.requests, 0);
    assert_eq!(
        backend.range_calls.load(Ordering::SeqCst),
        calls_after_dir + 1,
        "concurrent sibling reads in the same frame must share one range GET"
    );

    let dir = state.slab_reads.directories.get(&key).unwrap();
    let good_range = dir.frame_ranges(&[id_a]).unwrap().unwrap()[0].clone();
    let bad_range = dir.frame_ranges(&[id_pad2]).unwrap().unwrap()[0].clone();
    assert_ne!(good_range, bad_range);
    let mut corrupted = sealed.bytes;
    corrupted[bad_range.start as usize] ^= 0xff;
    backend
        .put(&slab.object_key, corrupted.into())
        .await
        .unwrap();
    let calls_before_bad = backend.range_calls.load(Ordering::SeqCst);
    backend.gate_call.store(calls_before_bad, Ordering::SeqCst);

    let mut bad_leader = SlabIo::new(&state, &slab);
    let mut bad_follower = SlabIo::new(&state, &slab);
    let bad_first = bad_leader.read(&state, repo, vec![id_pad2], true);
    let bad_second = bad_follower.read(&state, repo, vec![id_pad2], true);
    tokio::pin!(bad_first, bad_second);
    assert!(futures_util::poll!(&mut bad_first).is_pending());
    assert!(futures_util::poll!(&mut bad_second).is_pending());
    gate.wait().await;
    assert!(bad_first.await.is_err());
    assert!(bad_second.await.is_err());
    assert!(
        !state
            .slab_reads
            .web_bytes
            .contains(&WebBytesKey::Frame(key, bad_range))
    );
}

#[tokio::test]
async fn oversized_index_bounds_background_warm_and_recovers_for_foreground_reads() {
    let mut state = AppState::test_state();
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));
    let repo = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };
    let zone = ZoneId::parse("public").unwrap();
    let kek = crate::vcs::storage::zone_kek(&state, repo, &zone).unwrap();
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut small_blobs = Vec::new();
    for i in 0..2400_u32 {
        let payload = format!("tiny-blob-{i:05}").into_bytes();
        let id = blob_id(&payload);
        writer.append(id, &payload).unwrap();
        small_blobs.push((id, payload));
    }
    let frame0_flush = vec![7_u8; 256 * 1024];
    writer
        .append(blob_id(&frame0_flush), &frame0_flush)
        .unwrap();
    for _ in 0..2 {
        let mut pad = vec![0_u8; 300 * 1024];
        getrandom::fill(&mut pad).unwrap();
        writer.append(blob_id(&pad), &pad).unwrap();
    }
    let sealed = writer.seal().unwrap();
    let slab_len = sealed.bytes.len() as u64;
    let layout = SlabLayout::open(
        &sealed.bytes[..SlabLayout::HEADER_LEN as usize],
        &sealed.bytes[sealed.bytes.len() - SlabLayout::FOOTER_LEN as usize..],
        slab_len,
        &kek,
    )
    .unwrap();
    let index_range = layout.index_range();
    let index_len = index_range.end - index_range.start;
    assert!(slab_len > WEB_RANGE_THRESHOLD && slab_len <= MEDIUM_INDEX_PROBE_MAX_SLAB_BYTES);
    assert!(index_range.start < directory_tail_start(slab_len));

    let slab = SlabRef {
        zone,
        slab_id: hex::encode(sealed.slab_id),
        object_key: "oversized-index-test".into(),
        compressed_bytes: slab_len,
    };
    state
        .object_backend
        .put(&slab.object_key, Bytes::from(sealed.bytes.clone()))
        .await
        .unwrap();

    let key = CacheKey::new(repo, &slab);
    let mut warm = SlabIo::new(&state, &slab);
    assert_eq!(
        warm.warm_directory(&state, repo, &key).await.unwrap(),
        DirectoryWarm::IndexExceedsProbe
    );
    assert_eq!(warm.requests, 2);
    assert_eq!(warm.transferred, directory_probe_bytes(slab_len));
    assert!(!state.slab_reads.directories.contains(&key));
    assert!(plan_directory_targets(&state.slab_reads, repo, vec![slab.clone()]).is_empty());

    let mut repeat_warm = SlabIo::new(&state, &slab);
    assert_eq!(
        repeat_warm
            .warm_directory(&state, repo, &key)
            .await
            .unwrap(),
        DirectoryWarm::IndexExceedsProbe
    );
    assert_eq!(repeat_warm.requests, 0);
    assert_eq!(repeat_warm.transferred, 0);

    let mut fg = SlabIo::new(&state, &slab);
    let got = fg
        .read_web(&state, repo, vec![small_blobs[0].0])
        .await
        .unwrap();
    assert_eq!(got[&small_blobs[0].0], small_blobs[0].1);
    assert_eq!(fg.mode, "range");
    assert_eq!(fg.requests, 4);
    let dir = state.slab_reads.directories.get(&key).unwrap();
    let frame_range = dir.frame_ranges(&[small_blobs[0].0]).unwrap().unwrap()[0].clone();
    assert_eq!(
        fg.transferred,
        SlabLayout::HEADER_LEN
            + index_len
            + SlabLayout::FOOTER_LEN
            + (frame_range.end - frame_range.start)
    );

    let gate = Arc::new(Barrier::new(2));
    let backend = Arc::new(RangeBarrierBackend {
        inner: MemoryBackend::default(),
        range_calls: AtomicUsize::new(0),
        gate_call: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });
    backend
        .put(&slab.object_key, Bytes::from(sealed.bytes))
        .await
        .unwrap();
    state.object_backend = backend;
    state.slab_reads = Arc::new(SlabReads::new(Some(true)));

    let mut racing_warm = SlabIo::new(&state, &slab);
    let mut racing_fg = SlabIo::new(&state, &slab);
    {
        let warm_fut = racing_warm.warm_directory(&state, repo, &key);
        let fg_fut = racing_fg.read_web(&state, repo, vec![small_blobs[1].0]);
        tokio::pin!(warm_fut, fg_fut);
        assert!(futures_util::poll!(&mut warm_fut).is_pending());
        assert!(futures_util::poll!(&mut fg_fut).is_pending());
        gate.wait().await;
        assert_eq!(warm_fut.await.unwrap(), DirectoryWarm::IndexExceedsProbe);
        assert_eq!(fg_fut.await.unwrap()[&small_blobs[1].0], small_blobs[1].1);
    }
    assert_eq!(racing_warm.requests, 2);
    assert_eq!(racing_warm.transferred, directory_probe_bytes(slab_len));
    assert_eq!(racing_fg.requests, 4);
}
