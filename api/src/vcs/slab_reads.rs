use super::storage::{SlabRef, backend_error, vcs_error};
use crate::{error::ApiError, lru::Lru, state::AppState};
use axum::body::Bytes;
use futures_util::{
    FutureExt as _, TryFutureExt as _,
    future::{BoxFuture, Shared, WeakShared},
};
use scope_storage::{ObjectBackend, ObjectRange};
use scope_vcs::{Incarnation, ObjectId, SlabDirectory, SlabLayout, SlabReader, VcsError};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};
use tokio::{io::AsyncReadExt as _, sync::Semaphore, time::Instant};

const MAX_SLAB_READ_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DIRECTORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIRECTORIES: usize = 128;
const MAX_SEALED_BYTES: usize = 256 * 1024 * 1024;
const MAX_SEALED_SLABS: usize = 4096;
const LARGEST_CACHED_SLAB_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_BUCKET_READS: usize = 8;
const MAX_UNPACKING: usize = 8;
const UNUSED_SLAB_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const UNUSED_SLAB_SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);
const DOWNLOAD_JOIN_WINDOW: Duration = Duration::from_secs(5);

type Blobs = BTreeMap<ObjectId, Vec<u8>>;
type SealedBytes = Arc<Vec<u8>>;
type Downloading = BoxFuture<'static, Result<SealedBytes, ApiError>>;

pub(crate) struct SlabReads {
    range_reads: bool,
    slots: Semaphore,
    unpacking: Arc<Semaphore>,
    directories: Lru<CacheKey, SlabDirectory>,
    sealed: Lru<String, Vec<u8>>,
    downloads: Mutex<HashMap<String, (Instant, WeakShared<Downloading>)>>,
    sweeping: Mutex<bool>,
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    repo: String,
    incarnation: String,
    slab: SlabRef,
    version: u32,
    header: Vec<u8>,
    total: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SlabRead {
    Sparse,
    Whole,
    FromBucket,
}

impl SlabReads {
    pub(crate) fn new(range_reads: bool) -> Self {
        Self::with_memory(range_reads, MAX_SEALED_BYTES)
    }

    pub(crate) fn with_memory(range_reads: bool, sealed_bytes: usize) -> Self {
        Self {
            range_reads,
            slots: Semaphore::new(MAX_BUCKET_READS),
            unpacking: Arc::new(Semaphore::new(MAX_UNPACKING)),
            directories: Lru::new(MAX_DIRECTORY_BYTES, MAX_DIRECTORIES),
            sealed: Lru::new(sealed_bytes, MAX_SEALED_SLABS),
            downloads: Mutex::default(),
            sweeping: Mutex::default(),
        }
    }

    pub(super) fn forget(&self, object_key: &str) {
        self.sealed.remove(&object_key.to_owned());
    }

    fn keep(self: &Arc<Self>, object_key: &str, bytes: SealedBytes) {
        let size = object_key.len() + bytes.capacity();
        if size > LARGEST_CACHED_SLAB_BYTES {
            return;
        }
        let mut sweeping = self.sweeping.lock().unwrap_or_else(PoisonError::into_inner);
        self.sealed.insert(object_key.to_owned(), bytes, size);
        if !std::mem::replace(&mut sweeping, true) {
            tokio::spawn(sweep(Arc::downgrade(self)));
        }
    }

    fn expire(&self, idle: Duration) -> bool {
        let mut sweeping = self.sweeping.lock().unwrap_or_else(PoisonError::into_inner);
        *sweeping = self.sealed.expire(idle);
        *sweeping
    }

    fn join(
        &self,
        object_key: &str,
        read: impl Future<Output = Result<Vec<u8>, ApiError>> + Send + 'static,
    ) -> (Shared<Downloading>, bool) {
        let mut downloads = self
            .downloads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((started, download)) = downloads.get(object_key)
            && started.elapsed() < DOWNLOAD_JOIN_WINDOW
            && let Some(download) = download.upgrade()
        {
            return (download, false);
        }
        downloads.retain(|_, (_, download)| download.upgrade().is_some());
        let download = read
            .map_ok(|mut bytes| {
                bytes.shrink_to_fit();
                Arc::new(bytes)
            })
            .boxed()
            .shared();
        if let Some(waiting) = download.downgrade() {
            downloads.insert(object_key.to_owned(), (Instant::now(), waiting));
        }
        (download, true)
    }
}

async fn sweep(reads: Weak<SlabReads>) {
    loop {
        tokio::time::sleep(UNUSED_SLAB_SWEEP_INTERVAL).await;
        if !reads
            .upgrade()
            .is_some_and(|reads| reads.expire(UNUSED_SLAB_LIFETIME))
        {
            return;
        }
    }
}

pub(super) async fn read_slab_bytes(
    backend: &dyn ObjectBackend,
    key: &str,
) -> Result<Vec<u8>, ApiError> {
    let reader = backend.read(key).await.map_err(backend_error)?;
    let mut bytes = Vec::new();
    reader
        .take(MAX_SLAB_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(backend_error)?;
    if bytes.len() as u64 > MAX_SLAB_READ_BYTES {
        return Err(vcs_error(VcsError::Integrity("slab length")));
    }
    Ok(bytes)
}

struct SlabIo<'a> {
    backend: &'a Arc<dyn ObjectBackend>,
    slab: &'a SlabRef,
    read: SlabRead,
    requests: usize,
    transferred: u64,
    total: u64,
    cache_hit: bool,
    mode: &'static str,
}

impl<'a> SlabIo<'a> {
    fn new(state: &'a AppState, slab: &'a SlabRef, read: SlabRead) -> Self {
        Self {
            backend: &state.object_backend,
            slab,
            read,
            requests: 0,
            transferred: 0,
            total: 0,
            cache_hit: false,
            mode: "whole",
        }
    }

    async fn range(&mut self, range: Range<u64>) -> Result<Option<Bytes>, ApiError> {
        self.requests += 1;
        let Some(ObjectRange { bytes, total_bytes }) = self
            .backend
            .read_range(&self.slab.object_key, range.clone())
            .await
            .map_err(backend_error)?
        else {
            return Ok(None);
        };
        self.transferred += bytes.len() as u64;
        if total_bytes > MAX_SLAB_READ_BYTES
            || total_bytes < range.end
            || bytes.len() as u64 != range.end - range.start
            || (self.total != 0 && self.total != total_bytes)
        {
            return Err(vcs_error(VcsError::Integrity("slab range")));
        }
        self.total = total_bytes;
        Ok(Some(bytes))
    }

    async fn required_range(&mut self, range: Range<u64>) -> Result<Bytes, ApiError> {
        self.range(range)
            .await?
            .ok_or_else(|| backend_error("backend stopped supporting ranges"))
    }

    async fn unpack(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        bytes: SealedBytes,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        if self.total != 0 && self.total != bytes.len() as u64 {
            return Err(vcs_error(VcsError::Integrity("slab length")));
        }
        self.total = bytes.len() as u64;
        let version = SlabLayout::key_version(&bytes).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let expected = self.slab.slab_id.clone();
        let permit = state
            .slab_reads
            .unpacking
            .clone()
            .acquire_owned()
            .await
            .map_err(ApiError::internal)?;
        blocking(move || {
            let _unpacking = permit;
            let reader = SlabReader::open(&bytes, &kek)?;
            verify_id(reader.slab_id(), &expected)?;
            reader.read_objects(&wanted)
        })
        .await
    }

    async fn cached(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: &[ObjectId],
    ) -> Option<Blobs> {
        if self.read == SlabRead::FromBucket {
            return None;
        }
        let key = &self.slab.object_key;
        let bytes = state.slab_reads.sealed.get(key)?;
        match self.unpack(state, repo, bytes, wanted.to_vec()).await {
            Ok(blobs) => {
                self.cache_hit = true;
                self.mode = "cached";
                Some(blobs)
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    object_key = key,
                    "dropped an unreadable cached slab"
                );
                state.slab_reads.forget(key);
                self.total = 0;
                None
            }
        }
    }

    async fn fetch(&mut self) -> Result<SealedBytes, ApiError> {
        self.requests += 1;
        let bytes = read_slab_bytes(self.backend.as_ref(), &self.slab.object_key).await?;
        self.transferred += bytes.len() as u64;
        Ok(Arc::new(bytes))
    }

    async fn whole(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        let key = &self.slab.object_key;
        if self.read == SlabRead::FromBucket {
            let bytes = self.fetch().await?;
            return self.unpack(state, repo, bytes, wanted).await;
        }
        let (backend, object_key) = (self.backend.clone(), key.clone());
        let read = async move { read_slab_bytes(backend.as_ref(), &object_key).await };
        let (download, started) = state.slab_reads.join(key, read);
        let bytes = if started {
            self.requests += 1;
            let bytes = download.clone().await?;
            self.transferred += bytes.len() as u64;
            bytes
        } else {
            match download.clone().await {
                Ok(bytes) => bytes,
                Err(_) => self.fetch().await?,
            }
        };
        let blobs = self.unpack(state, repo, bytes.clone(), wanted).await?;
        state.slab_reads.keep(key, bytes);
        drop(download);
        Ok(blobs)
    }

    async fn read(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        if self.read == SlabRead::Whole || !state.slab_reads.range_reads {
            return self.whole(state, repo, wanted).await;
        }
        self.mode = "range";
        let Some(header) = self.range(0..SlabLayout::HEADER_LEN).await? else {
            self.mode = "unsupported";
            return self.whole(state, repo, wanted).await;
        };
        let version = SlabLayout::key_version(&header).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let key = CacheKey {
            repo: repo.repo_id.into(),
            incarnation: repo.incarnation_id.into(),
            slab: self.slab.clone(),
            version,
            header: header.to_vec(),
            total: self.total,
        };
        let directory = if let Some(directory) = state.slab_reads.directories.get(&key) {
            self.cache_hit = true;
            directory
        } else {
            let footer = self
                .required_range(self.total - SlabLayout::FOOTER_LEN..self.total)
                .await?;
            let layout = SlabLayout::open(&header, &footer, self.total, &kek).map_err(vcs_error)?;
            let sealed = self.required_range(layout.index_range()).await?;
            let directory = Arc::new(blocking(move || layout.open_index(&sealed)).await?);
            verify_id(directory.slab_id(), &self.slab.slab_id).map_err(vcs_error)?;
            let bytes = directory.memory_bytes();
            let directories = &state.slab_reads.directories;
            directories.insert(key, directory.clone(), bytes);
            directory
        };
        let Some(ranges) = directory.frame_ranges(&wanted).map_err(vcs_error)? else {
            self.mode = "dense";
            return self.whole(state, repo, wanted).await;
        };
        let mut chunks = Vec::with_capacity(ranges.len());
        for range in ranges {
            chunks.push((range.start, self.required_range(range).await?));
        }
        blocking(move || directory.read_objects(&wanted, &chunks)).await
    }
}

fn verify_id(actual: [u8; 16], expected: &str) -> Result<(), VcsError> {
    if hex::encode(actual) != expected {
        return Err(VcsError::Integrity("slab id"));
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VcsError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(ApiError::internal)?
        .map_err(vcs_error)
}

pub(super) async fn open_slab(
    state: &AppState,
    repo: Incarnation<'_>,
    slab: &SlabRef,
    wanted: Vec<ObjectId>,
    read: SlabRead,
) -> Result<Blobs, ApiError> {
    let start = Instant::now();
    let mut wait = Duration::ZERO;
    let mut io = SlabIo::new(state, slab, read);
    let requested = wanted.len();
    let result = if let Some(blobs) = io.cached(state, repo, &wanted).await {
        Ok(blobs)
    } else {
        let queued = Instant::now();
        let _slot = state
            .slab_reads
            .slots
            .acquire()
            .await
            .map_err(ApiError::internal)?;
        wait = queued.elapsed();
        match io.cached(state, repo, &wanted).await {
            Some(blobs) => Ok(blobs),
            None => io.read(state, repo, wanted).await,
        }
    };
    let returned_bytes = result
        .as_ref()
        .map_or(0, |blobs| blobs.values().map(Vec::len).sum::<usize>());
    tracing::info!(
        mode = io.mode,
        cache_hit = io.cache_hit,
        requested,
        requests = io.requests,
        transferred_bytes = io.transferred,
        returned_bytes,
        slab_bytes = io.total,
        wait_us = wait.as_micros() as u64,
        elapsed_us = start.elapsed().as_micros() as u64,
        success = result.is_ok(),
        "native VCS slab read"
    );
    result
}

#[cfg(test)]
mod silent_bucket_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::views::ZoneId;
    use scope_storage::FileBackend;
    use scope_vcs::{SlabWriter, blob_id};

    pub(super) const REPO: Incarnation<'static> = Incarnation {
        repo_id: "repo",
        incarnation_id: "inc",
    };

    pub(super) async fn stored_slab(state: &AppState) -> (SlabRef, Vec<ObjectId>, Bytes) {
        let zone = ZoneId::parse("public").unwrap();
        let kek = crate::vcs::storage::zone_kek(state, REPO, &zone).unwrap();
        let mut writer = SlabWriter::new(&kek).unwrap();
        let mut ids = Vec::new();
        for seed in 0..5 {
            let bytes = vec![seed; 256 * 1024];
            let id = blob_id(&bytes);
            ids.push(id);
            writer.append(id, &bytes).unwrap();
        }
        let sealed = writer.seal().unwrap();
        let slab = SlabRef {
            zone,
            slab_id: hex::encode(sealed.slab_id),
            object_key: "test".into(),
        };
        let contents = Bytes::from(sealed.bytes);
        let backend = &state.object_backend;
        let stored = backend.put(&slab.object_key, contents.clone());
        stored.await.unwrap();
        (slab, ids, contents)
    }

    #[tokio::test]
    async fn sparse_and_whole_reads_verify_slab_identity_membership_and_frames() {
        let mut state = AppState::test_state();
        state.slab_reads = Arc::new(SlabReads::new(true));
        let repo = REPO;
        let (slab, ids, contents) = stored_slab(&state).await;
        let wrong = SlabRef {
            slab_id: "00".repeat(16),
            ..slab.clone()
        };

        let mut sparse = SlabIo::new(&state, &slab, SlabRead::Sparse);
        let one = sparse.read(&state, repo, vec![ids[0]]).await.unwrap();
        assert_eq!(one, BTreeMap::from([(ids[0], vec![0; 256 * 1024])]));
        assert!(sparse.transferred < sparse.total);
        let mut cached = SlabIo::new(&state, &slab, SlabRead::Sparse);
        let two = cached.read(&state, repo, ids[..2].to_vec()).await.unwrap();
        assert!(cached.cache_hit);
        assert_eq!(
            cached.requests, 2,
            "one header and one contiguous frame range"
        );
        let mut dense = SlabIo::new(&state, &slab, SlabRead::Sparse);
        let all = dense.read(&state, repo, ids.clone()).await.unwrap();
        assert_eq!(dense.mode, "dense");
        let mut direct = SlabIo::new(&state, &slab, SlabRead::Sparse);
        assert_eq!(direct.whole(&state, repo, ids.clone()).await.unwrap(), all);
        assert_eq!(direct.requests, 1);
        assert_eq!(
            two,
            all.into_iter()
                .filter(|(id, _)| ids[..2].contains(id))
                .collect()
        );

        for enabled in [false, true] {
            state.slab_reads = Arc::new(SlabReads::new(enabled));
            if enabled {
                state.object_backend = Arc::new(FileBackend::new(state.data_dir.as_ref()).unwrap());
                state
                    .object_backend
                    .put(&slab.object_key, contents.clone())
                    .await
                    .unwrap();
            }
            assert_eq!(
                open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Sparse)
                    .await
                    .unwrap(),
                one
            );
            assert!(
                open_slab(&state, repo, &wrong, vec![ids[0]], SlabRead::Sparse)
                    .await
                    .is_err()
            );
            assert!(
                open_slab(
                    &state,
                    repo,
                    &slab,
                    vec![ids[0], blob_id(b"missing")],
                    SlabRead::Sparse
                )
                .await
                .is_err()
            );
        }
        let mut corrupted = contents.to_vec();
        corrupted[SlabLayout::HEADER_LEN as usize] ^= 1;
        state
            .object_backend
            .put(&slab.object_key, corrupted.into())
            .await
            .unwrap();
        assert!(
            open_slab(&state, repo, &slab, vec![ids[0]], SlabRead::Sparse)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn only_intact_slabs_are_remembered_and_verification_reads_the_bucket() {
        let state = AppState::test_state();
        let (slab, ids, contents) = stored_slab(&state).await;
        let put = |bytes: Bytes| state.object_backend.put(&slab.object_key, bytes);
        let open = |id: usize, read| open_slab(&state, REPO, &slab, vec![ids[id]], read);

        put(contents.slice(..contents.len() - 1)).await.unwrap();
        assert!(open(0, SlabRead::Sparse).await.is_err());
        let mut last_frame = contents.to_vec();
        let footer = SlabLayout::FOOTER_LEN as usize;
        let kek = crate::vcs::storage::zone_kek(&state, REPO, &slab.zone).unwrap();
        let layout = SlabLayout::open(
            &contents[..SlabLayout::HEADER_LEN as usize],
            &contents[contents.len() - footer..],
            contents.len() as u64,
            &kek,
        )
        .unwrap();
        last_frame[layout.index_range().start as usize - 1] ^= 1;
        put(last_frame.into()).await.unwrap();
        open(0, SlabRead::Sparse).await.unwrap();
        assert!(open(4, SlabRead::Sparse).await.is_err());

        put(contents.clone()).await.unwrap();
        let whole = open(4, SlabRead::Sparse).await.unwrap();
        state.object_backend.delete(&slab.object_key).await.unwrap();
        assert_eq!(open(4, SlabRead::Whole).await.unwrap(), whole);
        assert!(open(4, SlabRead::FromBucket).await.is_err());

        crate::vcs::storage::delete_stored_slab(&state, &slab.object_key)
            .await
            .unwrap();
        assert!(open(4, SlabRead::Sparse).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_survives_its_first_reader_but_stops_collecting_when_it_hangs() {
        let reads = SlabReads::new(false);
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let start = || {
            let (started, gate) = (started.clone(), gate.clone());
            reads.join("slab", async move {
                started.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                gate.acquire().await.unwrap().forget();
                Ok(b"sealed".to_vec())
            })
        };
        let (mut first, _) = start();
        let (mut second, joined) = start();
        assert!(!joined);
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut second).is_pending());
        drop(first);
        gate.add_permits(1);
        assert_eq!(second.await.unwrap().as_slice(), b"sealed");

        let (mut hung, _) = start();
        assert!(futures_util::poll!(&mut hung).is_pending());
        tokio::time::advance(DOWNLOAD_JOIN_WINDOW).await;
        let (mut fresh, alone) = start();
        assert!(alone);
        assert!(futures_util::poll!(&mut fresh).is_pending());
        assert_eq!(started.load(std::sync::atomic::Ordering::Relaxed), 3);
    }
}
