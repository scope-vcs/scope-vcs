use super::super::storage::SlabRef;
use scope_vcs::{AuthenticatedFrame, Incarnation, SlabDirectory};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};
use tokio::sync::Semaphore;

const MAX_DIRECTORY_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIRECTORIES: usize = 256;
const MAX_FRAME_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_FRAMES: usize = 512;
const MAX_CACHED_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlabRangeReadPolicy {
    WebDefault,
    Enabled,
    Disabled,
}

impl SlabRangeReadPolicy {
    pub(crate) fn from_env_value(value: Option<bool>) -> Self {
        match value {
            None => Self::WebDefault,
            Some(true) => Self::Enabled,
            Some(false) => Self::Disabled,
        }
    }

    pub(super) fn allows(self, mode: SlabReadMode) -> bool {
        match (self, mode) {
            (Self::Enabled, SlabReadMode::Standard | SlabReadMode::WebFile)
            | (Self::WebDefault, SlabReadMode::WebFile) => true,
            (Self::Disabled, SlabReadMode::Standard | SlabReadMode::WebFile)
            | (Self::WebDefault, SlabReadMode::Standard)
            | (Self::WebDefault | Self::Enabled | Self::Disabled, SlabReadMode::Whole) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::vcs) enum SlabReadMode {
    Whole,
    Standard,
    WebFile,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct DirectoryKey {
    repo: String,
    incarnation: String,
    zone: String,
    slab_id: String,
    object_key: String,
}

impl DirectoryKey {
    pub(super) fn new(repo: Incarnation<'_>, slab: &SlabRef) -> Self {
        Self {
            repo: repo.repo_id.into(),
            incarnation: repo.incarnation_id.into(),
            zone: slab.zone.as_str().into(),
            slab_id: slab.slab_id.clone(),
            object_key: slab.object_key.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FrameKey {
    slab: DirectoryKey,
    frame_index: u32,
}

#[derive(Clone)]
pub(super) struct CachedDirectory {
    pub(super) directory: Arc<SlabDirectory>,
    pub(super) total_bytes: u64,
}

#[derive(Clone)]
pub(super) struct CachedFrame {
    pub(super) frame: AuthenticatedFrame,
    pub(super) total_bytes: u64,
}

struct LruCache<K, V> {
    entries: VecDeque<(K, V, usize)>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl<K: Eq, V: Clone> LruCache<K, V> {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let position = self
            .entries
            .iter()
            .position(|(candidate, _, _)| candidate == key)?;
        let entry = self.entries.remove(position)?;
        let value = entry.1.clone();
        self.entries.push_back(entry);
        Some(value)
    }

    fn insert(&mut self, key: K, value: V, weight: usize) {
        if weight > self.max_bytes || self.max_entries == 0 {
            return;
        }
        if let Some(position) = self
            .entries
            .iter()
            .position(|(candidate, _, _)| *candidate == key)
            && let Some((_, _, old_weight)) = self.entries.remove(position)
        {
            self.bytes -= old_weight;
        }
        self.entries.push_back((key, value, weight));
        self.bytes += weight;
        while self.entries.len() > self.max_entries || self.bytes > self.max_bytes {
            if let Some((_, _, evicted)) = self.entries.pop_front() {
                self.bytes -= evicted;
            }
        }
    }
}

pub(crate) struct SlabReads {
    policy: SlabRangeReadPolicy,
    pub(super) slots: Semaphore,
    directories: Mutex<LruCache<DirectoryKey, CachedDirectory>>,
    frames: Mutex<LruCache<FrameKey, CachedFrame>>,
    slab_locks: Mutex<HashMap<DirectoryKey, Weak<tokio::sync::Mutex<()>>>>,
}

impl SlabReads {
    pub(crate) fn new(policy: SlabRangeReadPolicy) -> Self {
        Self {
            policy,
            slots: Semaphore::new(8),
            directories: Mutex::new(LruCache::new(MAX_DIRECTORIES, MAX_DIRECTORY_CACHE_BYTES)),
            frames: Mutex::new(LruCache::new(MAX_FRAMES, MAX_FRAME_CACHE_BYTES)),
            slab_locks: Mutex::default(),
        }
    }

    pub(super) fn allows(&self, mode: SlabReadMode) -> bool {
        self.policy.allows(mode)
    }

    fn directories(&self) -> MutexGuard<'_, LruCache<DirectoryKey, CachedDirectory>> {
        self.directories
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn frames(&self) -> MutexGuard<'_, LruCache<FrameKey, CachedFrame>> {
        self.frames.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn get_directory(&self, key: &DirectoryKey) -> Option<CachedDirectory> {
        self.directories().get(key)
    }

    pub(super) fn insert_directory(
        &self,
        key: DirectoryKey,
        directory: Arc<SlabDirectory>,
        total_bytes: u64,
    ) {
        let weight = directory.memory_bytes();
        self.directories().insert(
            key,
            CachedDirectory {
                directory,
                total_bytes,
            },
            weight,
        );
    }

    pub(super) fn get_frames(
        &self,
        slab: &DirectoryKey,
        indices: &[u32],
    ) -> BTreeMap<u32, CachedFrame> {
        let mut cache = self.frames();
        let mut found = BTreeMap::new();
        for &frame_index in indices {
            let key = FrameKey {
                slab: slab.clone(),
                frame_index,
            };
            if let Some(frame) = cache.get(&key) {
                found.insert(frame_index, frame);
            }
        }
        found
    }

    pub(super) fn insert_frames(
        &self,
        slab: &DirectoryKey,
        total_bytes: u64,
        frames: impl IntoIterator<Item = (u32, AuthenticatedFrame)>,
    ) {
        let mut cache = self.frames();
        for (frame_index, frame) in frames {
            let weight = frame.memory_bytes();
            if weight > MAX_CACHED_FRAME_BYTES {
                continue;
            }
            cache.insert(
                FrameKey {
                    slab: slab.clone(),
                    frame_index,
                },
                CachedFrame { frame, total_bytes },
                weight,
            );
        }
    }

    pub(super) fn slab_lock(&self, key: &DirectoryKey) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .slab_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        locks.retain(|_, weak| weak.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }
}
