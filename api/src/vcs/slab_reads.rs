use super::storage::{SlabRef, backend_error, vcs_error};
use crate::{error::ApiError, state::AppState};
use axum::body::Bytes;
use scope_storage::{ObjectBackend, ObjectRange};
use scope_vcs::{Incarnation, ObjectId, SlabDirectory, SlabLayout, SlabReader, VcsError};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};
use tokio::{io::AsyncReadExt as _, sync::Semaphore};

const MAX_SLAB_READ_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIRECTORIES: usize = 128;

type Blobs = BTreeMap<ObjectId, Vec<u8>>;

pub(crate) struct SlabReads {
    enabled: bool,
    slots: Semaphore,
    directories: Mutex<VecDeque<(CacheKey, Arc<SlabDirectory>)>>,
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

impl SlabReads {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            slots: Semaphore::new(8),
            directories: Mutex::default(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, VecDeque<(CacheKey, Arc<SlabDirectory>)>> {
        self.directories
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self, key: &CacheKey) -> Option<Arc<SlabDirectory>> {
        let mut entries = self.entries();
        let position = entries.iter().position(|(candidate, _)| candidate == key)?;
        let entry = entries.remove(position)?;
        let directory = entry.1.clone();
        entries.push_back(entry);
        Some(directory)
    }

    fn insert(&self, key: CacheKey, directory: Arc<SlabDirectory>) {
        if directory.memory_bytes() > MAX_CACHE_BYTES {
            return;
        }
        let mut entries = self.entries();
        if entries.iter().any(|(candidate, _)| *candidate == key) {
            return;
        }
        entries.push_back((key, directory));
        let mut bytes: usize = entries.iter().map(|(_, dir)| dir.memory_bytes()).sum();
        while entries.len() > MAX_DIRECTORIES || bytes > MAX_CACHE_BYTES {
            if let Some((_, evicted)) = entries.pop_front() {
                bytes -= evicted.memory_bytes();
            }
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

    async fn whole(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        self.requests += 1;
        let bytes = read_slab_bytes(self.backend, &self.slab.object_key).await?;
        self.transferred += bytes.len() as u64;
        if self.total != 0 && self.total != bytes.len() as u64 {
            return Err(vcs_error(VcsError::Integrity("slab length")));
        }
        self.total = bytes.len() as u64;
        let version = SlabLayout::key_version(&bytes).map_err(vcs_error)?;
        let kek =
            super::storage::reader_kek(&state.vcs_master_keys, repo, &self.slab.zone, version)?;
        let expected = self.slab.slab_id.clone();
        blocking(move || {
            let reader = SlabReader::open(&bytes, &kek)?;
            verify_id(reader.slab_id(), &expected)?;
            reader.read_objects(&wanted)
        })
        .await
    }

    async fn read(
        &mut self,
        state: &AppState,
        repo: Incarnation<'_>,
        wanted: Vec<ObjectId>,
    ) -> Result<Blobs, ApiError> {
        if !state.slab_reads.enabled {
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
        let directory = if let Some(directory) = state.slab_reads.get(&key) {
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
            state.slab_reads.insert(key, directory.clone());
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
    whole: bool,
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
    let result = if whole {
        io.whole(state, repo, wanted).await
    } else {
        io.read(state, repo, wanted).await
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
mod tests {
    use super::*;
    use scope_domain::views::ZoneId;
    use scope_storage::FileBackend;
    use scope_vcs::{SlabWriter, blob_id};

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
        let sealed = writer.seal().unwrap();
        let slab = SlabRef {
            zone,
            slab_id: hex::encode(sealed.slab_id),
            object_key: "test".into(),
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
        let one = sparse.read(&state, repo, vec![ids[0]]).await.unwrap();
        assert_eq!(one, BTreeMap::from([(ids[0], vec![0; 256 * 1024])]));
        assert!(sparse.transferred < sparse.total);
        let mut cached = SlabIo::new(&state, &slab);
        let two = cached.read(&state, repo, ids[..2].to_vec()).await.unwrap();
        assert!(cached.cache_hit);
        assert_eq!(
            cached.requests, 2,
            "one header and one contiguous frame range"
        );
        let mut dense = SlabIo::new(&state, &slab);
        let all = dense.read(&state, repo, ids.clone()).await.unwrap();
        assert_eq!(dense.mode, "dense");
        let mut direct = SlabIo::new(&state, &slab);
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
                open_slab(&state, repo, &slab, vec![ids[0]], false)
                    .await
                    .unwrap(),
                one
            );
            assert!(
                open_slab(&state, repo, &wrong, vec![ids[0]], false)
                    .await
                    .is_err()
            );
            assert!(
                open_slab(
                    &state,
                    repo,
                    &slab,
                    vec![ids[0], blob_id(b"missing")],
                    false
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
            open_slab(&state, repo, &slab, vec![ids[0]], false)
                .await
                .is_err()
        );
    }
}
