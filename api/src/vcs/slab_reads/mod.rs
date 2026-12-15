mod cache;
mod direct;
#[cfg(test)]
mod tests;

pub(super) use cache::SlabReadMode;
pub(crate) use cache::{SlabRangeReadPolicy, SlabReads};

use super::storage::{SlabRef, WantedSlabObject, backend_error, vcs_error};
use crate::{error::ApiError, state::AppState};
use axum::body::Bytes;
use cache::{CachedDirectory, CachedFrame, DirectoryKey};
use direct::{DirectCacheOutcome, DirectReadOutcome, DirectTarget};
use futures_util::future::try_join_all;
use scope_storage::{ObjectBackend, ObjectRange};
use scope_vcs::{
    AuthenticatedFrame, Incarnation, ObjectId, SlabDirectory, SlabLayout, SlabReader, VcsError,
    ZoneKek,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt as _;

const MAX_SLAB_READ_BYTES: u64 = 256 * 1024 * 1024;
const SMALL_SLAB_WHOLE_BYTES: u64 = 384 * 1024;
const MIN_TAIL_READ_BYTES: u64 = 32 * 1024;
const MAX_TAIL_READ_BYTES: u64 = 192 * 1024;

type Blobs = BTreeMap<ObjectId, Vec<u8>>;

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

fn adaptive_tail_len(total: u64) -> u64 {
    let available = total.saturating_sub(SlabLayout::HEADER_LEN);
    (total / 48)
        .clamp(MIN_TAIL_READ_BYTES, MAX_TAIL_READ_BYTES)
        .min(available)
}

fn range_contained_in(range: &Range<u64>, chunk_start: u64, chunk_len: usize) -> bool {
    range.start >= chunk_start && range.end <= chunk_start.saturating_add(chunk_len as u64)
}

fn verify_length(expected: u64, actual: u64) -> Result<(), ApiError> {
    if expected != actual {
        return Err(vcs_error(VcsError::Integrity("slab length")));
    }
    Ok(())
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

struct SlabReadMetrics {
    mode: &'static str,
    directory_hit: bool,
    frame_hits: usize,
    requested: usize,
    requests: usize,
    transferred_bytes: u64,
    slab_bytes: u64,
    wait: Duration,
    elapsed: Duration,
}

fn log_slab_read(metrics: &SlabReadMetrics, result: &Result<Blobs, ApiError>) {
    let returned_bytes = result
        .as_ref()
        .map_or(0, |blobs| blobs.values().map(Vec::len).sum::<usize>());
    tracing::info!(
        mode = metrics.mode,
        cache_hit = result.is_ok() && metrics.requests == 0,
        directory_hit = metrics.directory_hit,
        frame_hits = metrics.frame_hits,
        requested = metrics.requested,
        requests = metrics.requests,
        transferred_bytes = metrics.transferred_bytes,
        returned_bytes,
        slab_bytes = metrics.slab_bytes,
        wait_us = metrics.wait.as_micros() as u64,
        elapsed_us = metrics.elapsed.as_micros() as u64,
        success = result.is_ok(),
        "native VCS slab read"
    );
}

fn cache_metrics(
    directory_hit: bool,
    frame_hits: usize,
    requested: usize,
    slab_bytes: u64,
    elapsed: Duration,
) -> SlabReadMetrics {
    SlabReadMetrics {
        mode: "cache",
        directory_hit,
        frame_hits,
        requested,
        requests: 0,
        transferred_bytes: 0,
        slab_bytes,
        wait: Duration::ZERO,
        elapsed,
    }
}

fn unwrap_cached_frames(
    entries: BTreeMap<u32, CachedFrame>,
    expected_total: u64,
) -> Result<BTreeMap<u32, AuthenticatedFrame>, (u64, ApiError)> {
    if let Some(mismatch) = entries
        .values()
        .find(|cached| cached.total_bytes != expected_total)
    {
        return Err((
            mismatch.total_bytes,
            vcs_error(VcsError::Integrity("slab length")),
        ));
    }
    Ok(entries
        .into_iter()
        .map(|(index, cached)| (index, cached.frame))
        .collect())
}

struct SlabIo<'a> {
    backend: &'a dyn ObjectBackend,
    slab: &'a SlabRef,
    requests: usize,
    transferred: u64,
    total: u64,
    directory_hit: bool,
    frame_hits: usize,
    mode: &'static str,
}

impl<'a> SlabIo<'a> {
    fn with_backend(backend: &'a dyn ObjectBackend, slab: &'a SlabRef, mode: &'static str) -> Self {
        Self {
            backend,
            slab,
            requests: 0,
            transferred: 0,
            total: slab.compressed_bytes,
            directory_hit: false,
            frame_hits: 0,
            mode,
        }
    }

    fn new(state: &'a AppState, slab: &'a SlabRef) -> Self {
        Self::with_backend(state.object_backend.as_ref(), slab, "whole")
    }

    fn record_range(
        &mut self,
        range: &Range<u64>,
        fetched: ObjectRange,
    ) -> Result<Bytes, ApiError> {
        self.transferred += fetched.bytes.len() as u64;
        if fetched.total_bytes > MAX_SLAB_READ_BYTES
            || fetched.total_bytes < range.end
            || fetched.bytes.len() as u64 != range.end - range.start
            || fetched.total_bytes != self.total
        {
            return Err(vcs_error(VcsError::Integrity("slab range")));
        }
        Ok(fetched.bytes)
    }

    async fn optional_range(&mut self, range: Range<u64>) -> Result<Option<Bytes>, ApiError> {
        self.requests += 1;
        let Some(fetched) = self
            .backend
            .read_range(&self.slab.object_key, range.clone())
            .await
            .map_err(backend_error)?
        else {
            return Ok(None);
        };
        self.record_range(&range, fetched).map(Some)
    }

    async fn required_range(&mut self, range: Range<u64>) -> Result<Bytes, ApiError> {
        self.optional_range(range)
            .await?
            .ok_or_else(|| backend_error("backend stopped supporting ranges"))
    }

    async fn required_ranges(
        &mut self,
        ranges: Vec<Range<u64>>,
    ) -> Result<Vec<(u64, Bytes)>, ApiError> {
        if ranges.len() == 1 {
            let range = ranges.into_iter().next().ok_or_else(|| {
                ApiError::internal_message("missing range in single-range slab fetch")
            })?;
            let start = range.start;
            return Ok(vec![(start, self.required_range(range).await?)]);
        }
        let backend = self.backend;
        let key = self.slab.object_key.as_str();
        self.requests += ranges.len();
        let fetched = try_join_all(ranges.into_iter().map(|range| async move {
            let result = backend
                .read_range(key, range.clone())
                .await
                .map_err(backend_error)?
                .ok_or_else(|| backend_error("backend stopped supporting ranges"))?;
            Ok::<_, ApiError>((range, result))
        }))
        .await?;
        fetched
            .into_iter()
            .map(|(range, object_range)| {
                let start = range.start;
                Ok((start, self.record_range(&range, object_range)?))
            })
            .collect()
    }

    async fn whole(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
        cache_for: Option<&DirectoryKey>,
    ) -> Result<Blobs, ApiError> {
        if cache_for.is_some() {
            self.mode = "small_whole";
        }
        self.requests += 1;
        let bytes = read_slab_bytes(self.backend, &self.slab.object_key).await?;
        let actual = bytes.len() as u64;
        self.transferred += actual;
        verify_length(self.total, actual)?;
        let version = SlabLayout::key_version(&bytes).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let expected = self.slab.slab_id.clone();
        let cache_frames = cache_for.is_some();
        let (cached, blobs) = blocking(move || {
            let reader = SlabReader::open(&bytes, &kek)?;
            verify_id(reader.slab_id(), &expected)?;
            let blobs = reader.read_objects(&wanted)?;
            let cached = if cache_frames {
                let frames = reader.authenticate_all_frames()?;
                Some((Arc::new(reader.into_directory()), frames))
            } else {
                None
            };
            Ok((cached, blobs))
        })
        .await?;
        if let (Some(dir_key), Some((directory, frames))) = (cache_for, cached) {
            state
                .slab_reads
                .insert_directory(dir_key.clone(), directory, actual);
            state.slab_reads.insert_frames(dir_key, actual, frames);
        }
        Ok(blobs)
    }

    async fn load_directory_with_kek(
        &mut self,
        resolve_kek: impl FnOnce(u32) -> Result<ZoneKek, ApiError>,
    ) -> Result<Option<(SlabDirectory, (u64, Bytes))>, ApiError> {
        if self.total < SlabLayout::HEADER_LEN + SlabLayout::FOOTER_LEN {
            return Err(vcs_error(VcsError::Malformed("slab length")));
        }
        let header_range = 0..SlabLayout::HEADER_LEN;
        let tail_start = self.total - adaptive_tail_len(self.total);
        let tail_range = tail_start..self.total;
        let backend = self.backend;
        let key = self.slab.object_key.as_str();
        self.requests += 2;
        let (header_opt, tail_opt) = tokio::try_join!(
            async {
                backend
                    .read_range(key, header_range.clone())
                    .await
                    .map_err(backend_error)
            },
            async {
                backend
                    .read_range(key, tail_range.clone())
                    .await
                    .map_err(backend_error)
            },
        )?;
        let (Some(header_fetched), Some(tail_fetched)) = (header_opt, tail_opt) else {
            return Ok(None);
        };
        let header = self.record_range(&header_range, header_fetched)?;
        let tail = self.record_range(&tail_range, tail_fetched)?;
        let footer_len = SlabLayout::FOOTER_LEN as usize;
        if tail.len() < footer_len {
            return Err(vcs_error(VcsError::Malformed("slab footer")));
        }
        let version = SlabLayout::key_version(&header).map_err(vcs_error)?;
        let kek = resolve_kek(version)?;
        let footer = &tail[tail.len() - footer_len..];
        let layout = SlabLayout::open(&header, footer, self.total, &kek).map_err(vcs_error)?;
        verify_id(layout.slab_id(), &self.slab.slab_id).map_err(vcs_error)?;
        let index_range = layout.index_range();
        let sealed = if index_range.start >= tail_start {
            let start = (index_range.start - tail_start) as usize;
            let end = (index_range.end - tail_start) as usize;
            tail.slice(start..end)
        } else {
            let prefix = self.required_range(index_range.start..tail_start).await?;
            let suffix_len = (index_range.end - tail_start) as usize;
            let mut combined = Vec::with_capacity(prefix.len() + suffix_len);
            combined.extend_from_slice(&prefix);
            combined.extend_from_slice(&tail[..suffix_len]);
            Bytes::from(combined)
        };
        let directory = blocking(move || layout.open_index(&sealed)).await?;
        verify_id(directory.slab_id(), &self.slab.slab_id).map_err(vcs_error)?;
        Ok(Some((directory, (tail_start, tail))))
    }

    async fn load_directory(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
    ) -> Result<Option<(Arc<SlabDirectory>, (u64, Bytes))>, ApiError> {
        let Some((directory, tail)) = self
            .load_directory_with_kek(|version| {
                super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)
            })
            .await?
        else {
            return Ok(None);
        };
        Ok(Some((Arc::new(directory), tail)))
    }

    async fn read(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        dir_key: &DirectoryKey,
        wanted: Vec<ObjectId>,
        direct_target: Option<DirectTarget>,
        read_mode: SlabReadMode,
    ) -> Result<Blobs, ApiError> {
        if !state.slab_reads.allows(read_mode) {
            return self.whole(state, repo, wanted, None).await;
        }
        if let Some(target) = direct_target
            && (self.total > SMALL_SLAB_WHOLE_BYTES
                || state.slab_reads.get_directory(dir_key).is_some())
        {
            match direct::read_direct(self, state, repo, dir_key, target).await? {
                DirectReadOutcome::Done(blobs) => return Ok(blobs),
                DirectReadOutcome::Unsupported => {
                    self.mode = "unsupported";
                    return self.whole(state, repo, wanted, None).await;
                }
                DirectReadOutcome::Fallback => {}
            }
        }
        let mut tail_chunk: Option<(u64, Bytes)> = None;
        let directory = if let Some(cached) = state.slab_reads.get_directory(dir_key) {
            self.directory_hit = true;
            verify_length(self.total, cached.total_bytes)?;
            cached.directory
        } else {
            let lock = state.slab_reads.slab_lock(dir_key);
            let _guard = lock.lock().await;
            if let Some(cached) = state.slab_reads.get_directory(dir_key) {
                self.directory_hit = true;
                verify_length(self.total, cached.total_bytes)?;
                cached.directory
            } else if self.total <= SMALL_SLAB_WHOLE_BYTES {
                return self.whole(state, repo, wanted, Some(dir_key)).await;
            } else {
                self.mode = "range";
                let Some((directory, tail)) = self.load_directory(state, repo).await? else {
                    self.mode = "unsupported";
                    return self.whole(state, repo, wanted, None).await;
                };
                state
                    .slab_reads
                    .insert_directory(dir_key.clone(), directory.clone(), self.total);
                tail_chunk = Some(tail);
                directory
            }
        };

        let needed = directory.object_frames(&wanted).map_err(vcs_error)?;
        let cached_frames =
            unwrap_cached_frames(state.slab_reads.get_frames(dir_key, &needed), self.total)
                .map_err(|(_, error)| error)?;
        self.frame_hits = cached_frames.len();
        if cached_frames.len() == needed.len() {
            self.mode = if self.requests == 0 { "cache" } else { "range" };
            return blocking(move || directory.read_objects_from_frames(&wanted, &cached_frames))
                .await;
        }

        self.mode = "range";
        let mut tail_frames = Vec::new();
        let mut fetch_frames = BTreeSet::new();
        for frame_index in needed {
            if cached_frames.contains_key(&frame_index) {
                continue;
            }
            let frame_range = directory.frame_range(frame_index).map_err(vcs_error)?;
            if let Some((tail_start, tail_bytes)) = &tail_chunk
                && range_contained_in(&frame_range, *tail_start, tail_bytes.len())
            {
                tail_frames.push(frame_index);
            } else {
                fetch_frames.insert(frame_index);
            }
        }

        let mut chunks = Vec::new();
        if !fetch_frames.is_empty() {
            let Some(ranges) = directory
                .ranges_for_frames(&fetch_frames)
                .map_err(vcs_error)?
            else {
                self.mode = "dense";
                return self.whole(state, repo, wanted, None).await;
            };
            chunks.extend(self.required_ranges(ranges).await?);
        }
        if !tail_frames.is_empty()
            && let Some(tail) = tail_chunk
        {
            chunks.push(tail);
        }
        let mut to_authenticate: Vec<u32> = fetch_frames.into_iter().collect();
        to_authenticate.extend(tail_frames);

        let (authenticated, blobs) = blocking(move || {
            let mut frames = cached_frames;
            let mut newly_authenticated = Vec::with_capacity(to_authenticate.len());
            for frame_index in to_authenticate {
                let frame = directory.authenticate_frame(frame_index, &chunks)?;
                frames.insert(frame_index, frame.clone());
                newly_authenticated.push((frame_index, frame));
            }
            let blobs = directory.read_objects_from_frames(&wanted, &frames)?;
            Ok((newly_authenticated, blobs))
        })
        .await?;

        state
            .slab_reads
            .insert_frames(dir_key, self.total, authenticated);
        Ok(blobs)
    }
}

pub(crate) async fn load_slab_directory_for_backfill(
    backend: &dyn ObjectBackend,
    slab: &SlabRef,
    kek: ZoneKek,
) -> Result<(SlabDirectory, u64), ApiError> {
    if slab.compressed_bytes > SMALL_SLAB_WHOLE_BYTES {
        let mut io = SlabIo::with_backend(backend, slab, "range");
        let mut kek = Some(kek);
        if let Some((directory, _)) = io
            .load_directory_with_kek(|version| {
                let kek = kek
                    .take()
                    .ok_or_else(|| ApiError::internal_message("missing slab backfill key"))?;
                if version != kek.key_version() {
                    return Err(vcs_error(VcsError::Authentication("slab key version")));
                }
                Ok(kek)
            })
            .await?
        {
            return Ok((directory, io.transferred));
        }
        let kek = kek.ok_or_else(|| ApiError::internal_message("missing slab backfill key"))?;
        return load_whole_directory_for_backfill(backend, slab, kek).await;
    }
    load_whole_directory_for_backfill(backend, slab, kek).await
}

async fn load_whole_directory_for_backfill(
    backend: &dyn ObjectBackend,
    slab: &SlabRef,
    kek: ZoneKek,
) -> Result<(SlabDirectory, u64), ApiError> {
    let bytes = read_slab_bytes(backend, &slab.object_key).await?;
    let transferred = bytes.len() as u64;
    verify_length(slab.compressed_bytes, transferred)?;
    let expected_id = slab.slab_id.clone();
    let directory = blocking(move || {
        let reader = SlabReader::open(&bytes, &kek)?;
        verify_id(reader.slab_id(), &expected_id)?;
        Ok(reader.into_directory())
    })
    .await?;
    Ok((directory, transferred))
}

async fn cached_directory_read(
    state: &AppState,
    dir_key: &DirectoryKey,
    cached: CachedDirectory,
    expected_total: u64,
    wanted_ids: &[ObjectId],
) -> Option<(usize, u64, Result<Blobs, ApiError>)> {
    if let Err(error) = verify_length(expected_total, cached.total_bytes) {
        return Some((0, cached.total_bytes, Err(error)));
    }
    let needed = match cached
        .directory
        .object_frames(wanted_ids)
        .map_err(vcs_error)
    {
        Ok(needed) => needed,
        Err(error) => return Some((0, cached.total_bytes, Err(error))),
    };
    let cached_entries = state.slab_reads.get_frames(dir_key, &needed);
    if cached_entries.len() != needed.len() {
        return None;
    }
    let cached_frames = match unwrap_cached_frames(cached_entries, expected_total) {
        Ok(frames) => frames,
        Err((total_bytes, error)) => return Some((0, total_bytes, Err(error))),
    };
    let directory = cached.directory;
    let frame_hits = cached_frames.len();
    let ids = wanted_ids.to_vec();
    let result = blocking(move || directory.read_objects_from_frames(&ids, &cached_frames)).await;
    Some((frame_hits, cached.total_bytes, result))
}

pub(super) async fn open_slab(
    state: &AppState,
    repo: Incarnation<'_>,
    slab: &SlabRef,
    wanted: Vec<WantedSlabObject>,
    read_mode: SlabReadMode,
) -> Result<Blobs, ApiError> {
    let start = Instant::now();
    let requested = wanted.len();
    let dir_key = DirectoryKey::new(repo, slab);
    let mut direct_target = if state.slab_reads.allows(read_mode) {
        DirectTarget::build(slab, &wanted, read_mode)
    } else {
        None
    };
    let wanted_ids: Vec<ObjectId> = wanted.iter().map(|item| item.object_id).collect();

    if state.slab_reads.allows(read_mode) {
        if let Some(target) = direct_target.as_ref() {
            match direct::try_cached(state, slab, &dir_key, target, start).await {
                DirectCacheOutcome::Hit(result) => return result,
                DirectCacheOutcome::Miss => {}
                DirectCacheOutcome::Fallback => direct_target = None,
            }
        }
        if let Some(cached) = state.slab_reads.get_directory(&dir_key)
            && let Some((frame_hits, total_bytes, result)) =
                cached_directory_read(state, &dir_key, cached, slab.compressed_bytes, &wanted_ids)
                    .await
        {
            log_slab_read(
                &cache_metrics(true, frame_hits, requested, total_bytes, start.elapsed()),
                &result,
            );
            return result;
        }
    }

    let _slot = state
        .slab_reads
        .slots
        .acquire()
        .await
        .map_err(ApiError::internal)?;
    let wait = start.elapsed();
    let mut io = SlabIo::new(state, slab);
    let result = if read_mode == SlabReadMode::Whole {
        io.whole(state, repo, wanted_ids, None).await
    } else {
        io.read(state, repo, &dir_key, wanted_ids, direct_target, read_mode)
            .await
    };
    log_slab_read(
        &SlabReadMetrics {
            mode: io.mode,
            directory_hit: io.directory_hit,
            frame_hits: io.frame_hits,
            requested,
            requests: io.requests,
            transferred_bytes: io.transferred,
            slab_bytes: io.total,
            wait,
            elapsed: start.elapsed(),
        },
        &result,
    );
    result
}
