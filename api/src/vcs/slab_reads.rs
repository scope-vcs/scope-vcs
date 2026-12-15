mod cache;
mod warm;

use super::storage::{SlabRef, backend_error, vcs_error};
use crate::{error::ApiError, state::AppState};
use axum::body::Bytes;
use cache::{CacheKey, Inflight, InflightSlot, SlabCache, WebBytesKey};
use futures_util::future::try_join_all;
use scope_storage::{ObjectBackend, ObjectRange};
use scope_vcs::{Incarnation, ObjectId, SlabDirectory, SlabLayout, SlabReader, VcsError};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::{io::AsyncReadExt as _, sync::Semaphore};
pub(super) use warm::on_web_tree_opened;
use warm::{WARM_CONCURRENCY, WarmKey};

const MAX_SLAB_READ_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DIRECTORY_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WEB_BYTES_CACHE_BYTES: usize = 64 * 1024 * 1024;
const WEB_RANGE_THRESHOLD: u64 = 512 * 1024;
const MEDIUM_INDEX_PROBE_MAX_SLAB_BYTES: u64 = 2 * 1024 * 1024;
const MEDIUM_INDEX_PROBE_BYTES: u64 = 64 * 1024;
const INDEX_PROBE_BYTES: u64 = 128 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 256;
const MAX_WEB_BYTES_ENTRIES: usize = 1024;

type Blobs = BTreeMap<ObjectId, Vec<u8>>;

pub(crate) struct SlabReads {
    enabled: Option<bool>,
    slots: Semaphore,
    warm_jobs: Arc<Semaphore>,
    warm_io_slots: Arc<Semaphore>,
    directories: SlabCache<CacheKey, Arc<SlabDirectory>>,
    skipped_warm_directories: SlabCache<CacheKey, ()>,
    web_bytes: SlabCache<WebBytesKey, Bytes>,
    directory_inflight: Inflight<CacheKey>,
    whole_inflight: Inflight<CacheKey>,
    frame_inflight: Inflight<WebBytesKey>,
    recent_warms: Mutex<VecDeque<(WarmKey, Instant)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SlabRead {
    Whole,
    Objects,
    Web,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectoryLoadMode {
    Required,
    ProbeOnly,
}

enum DirectoryLoad {
    Loaded {
        directory: Arc<SlabDirectory>,
        tail_data: Option<(u64, Bytes)>,
    },
    UnsupportedRanges,
    IndexExceedsProbe,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectoryWarm {
    Loaded,
    IndexExceedsProbe,
    UnsupportedRanges,
    Skipped,
}

pub(super) fn directory_probe_bytes(slab_bytes: u64) -> u64 {
    let target = if slab_bytes <= MEDIUM_INDEX_PROBE_MAX_SLAB_BYTES {
        MEDIUM_INDEX_PROBE_BYTES
    } else {
        INDEX_PROBE_BYTES
    };
    target.min(slab_bytes)
}

fn directory_tail_start(total: u64) -> u64 {
    let tail_bytes = directory_probe_bytes(total).saturating_sub(SlabLayout::HEADER_LEN);
    total.saturating_sub(tail_bytes).max(SlabLayout::HEADER_LEN)
}

impl SlabReads {
    fn use_web_ranges(&self, slab: &SlabRef) -> bool {
        self.enabled != Some(false) && slab.compressed_bytes > WEB_RANGE_THRESHOLD
    }

    pub(crate) fn new(enabled: Option<bool>) -> Self {
        Self {
            enabled,
            slots: Semaphore::new(8),
            warm_jobs: Arc::new(Semaphore::new(2)),
            warm_io_slots: Arc::new(Semaphore::new(WARM_CONCURRENCY)),
            directories: SlabCache::new(MAX_DIRECTORY_ENTRIES, MAX_DIRECTORY_CACHE_BYTES),
            skipped_warm_directories: SlabCache::new(MAX_DIRECTORY_ENTRIES, MAX_DIRECTORY_ENTRIES),
            web_bytes: SlabCache::new(MAX_WEB_BYTES_ENTRIES, MAX_WEB_BYTES_CACHE_BYTES),
            directory_inflight: Inflight::default(),
            whole_inflight: Inflight::default(),
            frame_inflight: Inflight::default(),
            recent_warms: Mutex::default(),
        }
    }
}

pub(super) async fn read_slab_bytes(
    backend: &dyn ObjectBackend,
    key: &str,
) -> Result<Vec<u8>, ApiError> {
    read_slab_bytes_with_hint(backend, key, 0).await
}

async fn read_slab_bytes_with_hint(
    backend: &dyn ObjectBackend,
    key: &str,
    capacity_hint: usize,
) -> Result<Vec<u8>, ApiError> {
    let reader = backend.read(key).await.map_err(backend_error)?;
    let mut bytes = Vec::with_capacity(capacity_hint.min(MAX_WEB_BYTES_CACHE_BYTES));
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

async fn fetch_range(
    backend: &dyn ObjectBackend,
    slab: &SlabRef,
    range: Range<u64>,
) -> Result<Option<Bytes>, ApiError> {
    let Some(ObjectRange { bytes, total_bytes }) = backend
        .read_range(&slab.object_key, range.clone())
        .await
        .map_err(backend_error)?
    else {
        return Ok(None);
    };
    if total_bytes > MAX_SLAB_READ_BYTES
        || total_bytes < range.end
        || bytes.len() as u64 != range.end - range.start
        || slab.compressed_bytes != total_bytes
    {
        return Err(vcs_error(VcsError::Integrity("slab range")));
    }
    Ok(Some(bytes))
}

struct SlabIo<'a> {
    backend: &'a dyn ObjectBackend,
    slab: &'a SlabRef,
    requests: usize,
    transferred: u64,
    total: u64,
    cache_hit: bool,
    mode: &'static str,
}

impl<'a> SlabIo<'a> {
    fn new(state: &'a AppState, slab: &'a SlabRef) -> Self {
        Self {
            backend: state.object_backend.as_ref(),
            slab,
            requests: 0,
            transferred: 0,
            total: slab.compressed_bytes,
            cache_hit: false,
            mode: "whole",
        }
    }

    async fn range(&mut self, range: Range<u64>) -> Result<Option<Bytes>, ApiError> {
        self.requests += 1;
        let result = fetch_range(self.backend, self.slab, range).await?;
        if let Some(bytes) = &result {
            self.transferred += bytes.len() as u64;
        }
        Ok(result)
    }

    async fn required_range(&mut self, range: Range<u64>) -> Result<Bytes, ApiError> {
        self.range(range)
            .await?
            .ok_or_else(|| backend_error("backend stopped supporting ranges"))
    }

    async fn required_ranges(
        &mut self,
        mut ranges: Vec<Range<u64>>,
    ) -> Result<Vec<(u64, Bytes)>, ApiError> {
        if ranges.len() == 1
            && let Some(range) = ranges.pop()
        {
            let start = range.start;
            let bytes = self.required_range(range).await?;
            return Ok(vec![(start, bytes)]);
        }
        let backend = self.backend;
        let slab = self.slab;
        let results = try_join_all(ranges.into_iter().map(|range| async move {
            let start = range.start;
            let bytes = fetch_range(backend, slab, range)
                .await?
                .ok_or_else(|| backend_error("backend stopped supporting ranges"))?;
            Ok::<_, ApiError>((start, bytes))
        }))
        .await?;
        self.requests += results.len();
        self.transferred += results
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .sum::<u64>();
        Ok(results)
    }

    async fn whole(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
        key: Option<CacheKey>,
    ) -> Result<Blobs, ApiError> {
        let cache = &state.slab_reads.web_bytes;
        let (bytes, _inflight_guard) = if let Some(cache_key) = key.as_ref() {
            let web_key = WebBytesKey::Whole(cache_key.clone());
            if let Some(bytes) = cache.get(&web_key) {
                self.cache_hit = true;
                (bytes, None)
            } else {
                let guard = match state.slab_reads.whole_inflight.acquire(cache_key.clone()) {
                    InflightSlot::Wait(mut rx) => {
                        if rx.wait_for(|done| *done).await.is_ok()
                            && let Some(bytes) = cache.get(&web_key)
                        {
                            self.cache_hit = true;
                            return self.open_whole_bytes(state, repo, wanted, bytes, key).await;
                        }
                        None
                    }
                    InflightSlot::Lead(guard) => Some(guard),
                };
                self.requests += 1;
                let bytes = read_slab_bytes_with_hint(
                    self.backend,
                    &self.slab.object_key,
                    self.total.min(MAX_SLAB_READ_BYTES) as usize,
                )
                .await?;
                self.transferred += bytes.len() as u64;
                (Bytes::from(bytes.into_boxed_slice()), guard)
            }
        } else {
            self.requests += 1;
            let bytes = read_slab_bytes_with_hint(
                self.backend,
                &self.slab.object_key,
                self.total.min(MAX_SLAB_READ_BYTES) as usize,
            )
            .await?;
            self.transferred += bytes.len() as u64;
            (Bytes::from(bytes.into_boxed_slice()), None)
        };
        self.open_whole_bytes(state, repo, wanted, bytes, key).await
    }

    async fn open_whole_bytes(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
        bytes: Bytes,
        key: Option<CacheKey>,
    ) -> Result<Blobs, ApiError> {
        if self.total != bytes.len() as u64 {
            return Err(vcs_error(VcsError::Integrity("slab length")));
        }
        if let Some(cache_key) = key.as_ref()
            && self.cache_hit
            && let Some(directory) = state.slab_reads.directories.get(cache_key)
        {
            return blocking(move || directory.read_objects(&wanted, &[(0, &bytes)])).await;
        }
        let version = SlabLayout::key_version(&bytes).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let expected = self.slab.slab_id.clone();
        let (objects, directory, bytes) = blocking(move || {
            let reader = SlabReader::open(&bytes, &kek)?;
            verify_id(reader.slab_id(), &expected)?;
            let objects = reader.read_objects(&wanted)?;
            Ok((objects, Arc::new(reader.into_directory()), bytes))
        })
        .await?;
        if let Some(cache_key) = key {
            state.slab_reads.directories.insert(
                cache_key.clone(),
                directory.clone(),
                directory.memory_bytes(),
            );
            if !self.cache_hit {
                let size = bytes.len();
                state
                    .slab_reads
                    .web_bytes
                    .insert(WebBytesKey::Whole(cache_key), bytes, size);
            }
        }
        Ok(objects)
    }

    async fn load_directory(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        key: &CacheKey,
    ) -> Result<Option<(Arc<SlabDirectory>, Option<(u64, Bytes)>)>, ApiError> {
        match self
            .load_directory_with_mode(state, repo, key, DirectoryLoadMode::Required)
            .await?
        {
            DirectoryLoad::Loaded {
                directory,
                tail_data,
            } => Ok(Some((directory, tail_data))),
            DirectoryLoad::UnsupportedRanges => Ok(None),
            DirectoryLoad::IndexExceedsProbe | DirectoryLoad::Skipped => Err(
                ApiError::internal_message("required directory load did not produce a directory"),
            ),
        }
    }

    async fn warm_directory(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        key: &CacheKey,
    ) -> Result<DirectoryWarm, ApiError> {
        match self
            .load_directory_with_mode(state, repo, key, DirectoryLoadMode::ProbeOnly)
            .await?
        {
            DirectoryLoad::Loaded { .. } => Ok(DirectoryWarm::Loaded),
            DirectoryLoad::IndexExceedsProbe => Ok(DirectoryWarm::IndexExceedsProbe),
            DirectoryLoad::UnsupportedRanges => Ok(DirectoryWarm::UnsupportedRanges),
            DirectoryLoad::Skipped => Ok(DirectoryWarm::Skipped),
        }
    }

    async fn load_directory_with_mode(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        key: &CacheKey,
        mode: DirectoryLoadMode,
    ) -> Result<DirectoryLoad, ApiError> {
        if !(SlabLayout::HEADER_LEN + SlabLayout::FOOTER_LEN..=MAX_SLAB_READ_BYTES)
            .contains(&self.total)
        {
            return Err(vcs_error(VcsError::Integrity("slab length")));
        }
        if let Some(directory) = state.slab_reads.directories.get(key) {
            self.cache_hit = true;
            return Ok(DirectoryLoad::Loaded {
                directory,
                tail_data: None,
            });
        }
        if mode == DirectoryLoadMode::ProbeOnly
            && state.slab_reads.skipped_warm_directories.contains(key)
        {
            return Ok(DirectoryLoad::IndexExceedsProbe);
        }
        let mut directory_guard = None;
        for attempt in 0..2 {
            match state.slab_reads.directory_inflight.acquire(key.clone()) {
                InflightSlot::Wait(mut rx) => {
                    if rx.wait_for(|done| *done).await.is_ok()
                        && let Some(directory) = state.slab_reads.directories.get(key)
                    {
                        self.cache_hit = true;
                        return Ok(DirectoryLoad::Loaded {
                            directory,
                            tail_data: None,
                        });
                    }
                    if mode == DirectoryLoadMode::ProbeOnly {
                        return Ok(if state.slab_reads.skipped_warm_directories.contains(key) {
                            DirectoryLoad::IndexExceedsProbe
                        } else {
                            DirectoryLoad::Skipped
                        });
                    }
                    if attempt == 1 {
                        break;
                    }
                }
                InflightSlot::Lead(guard) => {
                    if let Some(directory) = state.slab_reads.directories.get(key) {
                        self.cache_hit = true;
                        return Ok(DirectoryLoad::Loaded {
                            directory,
                            tail_data: None,
                        });
                    }
                    if mode == DirectoryLoadMode::ProbeOnly
                        && state.slab_reads.skipped_warm_directories.contains(key)
                    {
                        return Ok(DirectoryLoad::IndexExceedsProbe);
                    }
                    directory_guard = Some(guard);
                    break;
                }
            }
        }
        let start = directory_tail_start(self.total);
        let mut tail_io = SlabIo::new(state, self.slab);
        let end = self.total;
        let (header, tail) = tokio::try_join!(
            self.range(0..SlabLayout::HEADER_LEN),
            tail_io.range(start..end),
        )?;
        self.requests += tail_io.requests;
        self.transferred += tail_io.transferred;
        let (Some(header), Some(tail)) = (header, tail) else {
            return Ok(DirectoryLoad::UnsupportedRanges);
        };
        let version = SlabLayout::key_version(&header).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let footer_start = tail
            .len()
            .checked_sub(SlabLayout::FOOTER_LEN as usize)
            .ok_or_else(|| vcs_error(VcsError::Integrity("slab range")))?;
        let layout = SlabLayout::open(&header, &tail[footer_start..], self.total, &kek)
            .map_err(vcs_error)?;
        let index = layout.index_range();
        let (sealed, tail_data) = if index.start >= start {
            let prefix_len = (index.start - start) as usize;
            let tail_data = (mode == DirectoryLoadMode::Required && prefix_len > 0)
                .then(|| (start, tail.slice(..prefix_len)));
            (tail.slice(prefix_len..footer_start), tail_data)
        } else {
            if mode == DirectoryLoadMode::ProbeOnly {
                state
                    .slab_reads
                    .skipped_warm_directories
                    .insert(key.clone(), (), 1);
                return Ok(DirectoryLoad::IndexExceedsProbe);
            }
            let prefix = self.required_range(index.start..start).await?;
            let mut combined = Vec::with_capacity(prefix.len() + footer_start);
            combined.extend_from_slice(&prefix);
            combined.extend_from_slice(&tail[..footer_start]);
            (Bytes::from(combined), None)
        };
        let directory = Arc::new(blocking(move || layout.open_index(&sealed)).await?);
        verify_id(directory.slab_id(), &self.slab.slab_id).map_err(vcs_error)?;
        state.slab_reads.directories.insert(
            key.clone(),
            directory.clone(),
            directory.memory_bytes(),
        );
        drop(directory_guard);
        Ok(DirectoryLoad::Loaded {
            directory,
            tail_data,
        })
    }

    async fn read_web(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        let key = CacheKey::new(repo, self.slab);
        if let Some(bytes) = state
            .slab_reads
            .web_bytes
            .get(&WebBytesKey::Whole(key.clone()))
        {
            self.mode = "web";
            self.cache_hit = true;
            return self
                .open_whole_bytes(state, repo, wanted, bytes, Some(key))
                .await;
        }
        if !state.slab_reads.use_web_ranges(self.slab) {
            self.mode = "web";
            return self.whole(state, repo, wanted, Some(key)).await;
        }
        self.read(state, repo, wanted, true).await
    }

    async fn read(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
        cache_frames: bool,
    ) -> Result<Blobs, ApiError> {
        self.mode = "range";
        let key = CacheKey::new(repo, self.slab);
        let Some((directory, tail_data)) = self.load_directory(state, repo, &key).await? else {
            self.mode = "unsupported";
            return self.whole(state, repo, wanted, None).await;
        };
        let Some(ranges) = directory.frame_ranges(&wanted).map_err(vcs_error)? else {
            self.mode = "dense";
            return self.whole(state, repo, wanted, None).await;
        };
        let cache = &state.slab_reads.web_bytes;
        let mut chunks = Vec::with_capacity(ranges.len());
        let mut missing = Vec::new();
        let mut uncached_starts = Vec::new();
        let mut frame_guard = None;
        for range in ranges {
            if cache_frames
                && let Some(bytes) = cache.get(&WebBytesKey::Frame(key.clone(), range.clone()))
            {
                chunks.push((range.start, bytes));
            } else if let Some((start, tail)) = &tail_data
                && range.start >= *start
                && range.end <= *start + tail.len() as u64
            {
                let slice = &tail[(range.start - start) as usize..(range.end - start) as usize];
                chunks.push((range.start, Bytes::copy_from_slice(slice)));
                uncached_starts.push(range.start);
            } else {
                missing.push(range);
            }
        }
        if cache_frames
            && missing.len() == 1
            && let Some(range) = missing.pop()
        {
            let frame_key = WebBytesKey::Frame(key.clone(), range.clone());
            match state.slab_reads.frame_inflight.acquire(frame_key.clone()) {
                InflightSlot::Wait(mut rx) => {
                    if rx.wait_for(|done| *done).await.is_ok()
                        && let Some(bytes) = cache.get(&frame_key)
                    {
                        self.cache_hit = true;
                        chunks.push((range.start, bytes));
                    } else {
                        missing.push(range);
                    }
                }
                InflightSlot::Lead(guard) => {
                    if let Some(bytes) = cache.get(&frame_key) {
                        self.cache_hit = true;
                        chunks.push((range.start, bytes));
                    } else {
                        missing.push(range);
                        frame_guard = Some(guard);
                    }
                }
            }
        }
        for range in &missing {
            uncached_starts.push(range.start);
        }
        chunks.extend(self.required_ranges(missing).await?);
        chunks.sort_by_key(|(offset, _)| *offset);
        let (objects, chunks) = blocking(move || {
            let objects = directory.read_objects(&wanted, &chunks)?;
            Ok((objects, chunks))
        })
        .await?;
        if cache_frames {
            for (start, bytes) in chunks {
                if uncached_starts.contains(&start) {
                    let len = bytes.len();
                    let range = start..start + len as u64;
                    cache.insert(WebBytesKey::Frame(key.clone(), range), bytes, len);
                }
            }
        }
        drop(frame_guard);
        Ok(objects)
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
    mode: SlabRead,
) -> Result<Blobs, ApiError> {
    let start = Instant::now();
    let _slot = state
        .slab_reads
        .slots
        .acquire()
        .await
        .map_err(ApiError::internal)?;
    let wait = start.elapsed();
    let mut io = SlabIo::new(state, slab);
    let requested = wanted.len();
    let result = match mode {
        SlabRead::Whole => io.whole(state, repo, wanted, None).await,
        SlabRead::Web => io.read_web(state, repo, wanted).await,
        SlabRead::Objects
            if state.slab_reads.enabled != Some(true)
                || slab.compressed_bytes <= INDEX_PROBE_BYTES =>
        {
            io.whole(state, repo, wanted, None).await
        }
        SlabRead::Objects => io.read(state, repo, wanted, false).await,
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
mod tests;
