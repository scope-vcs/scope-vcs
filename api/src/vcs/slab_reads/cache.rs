use crate::vcs::storage::SlabRef;
use scope_vcs::Incarnation;
use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    repo: String,
    incarnation: String,
    slab: SlabRef,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum WebBytesKey {
    Whole(CacheKey),
    Frame(CacheKey, Range<u64>),
}

impl CacheKey {
    pub(super) fn new(repo: Incarnation<'_>, slab: &SlabRef) -> Self {
        Self {
            repo: repo.repo_id.into(),
            incarnation: repo.incarnation_id.into(),
            slab: slab.clone(),
        }
    }
}

struct CacheState<K, V> {
    entries: VecDeque<(K, V, usize)>,
    bytes: usize,
}

impl<K, V> Default for CacheState<K, V> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
        }
    }
}

pub(super) struct SlabCache<K, V> {
    state: Mutex<CacheState<K, V>>,
    max_entries: usize,
    max_bytes: usize,
}

impl<K, V> SlabCache<K, V> {
    pub(super) fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            state: Mutex::default(),
            max_entries,
            max_bytes,
        }
    }
}

impl<K: PartialEq, V: Clone> SlabCache<K, V> {
    fn lock(&self) -> MutexGuard<'_, CacheState<K, V>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn contains(&self, key: &K) -> bool {
        self.lock()
            .entries
            .iter()
            .any(|(candidate, ..)| candidate == key)
    }

    pub(super) fn get(&self, key: &K) -> Option<V> {
        let mut state = self.lock();
        let position = state
            .entries
            .iter()
            .position(|(candidate, ..)| candidate == key)?;
        let entry = state.entries.remove(position)?;
        let value = entry.1.clone();
        state.entries.push_back(entry);
        Some(value)
    }

    pub(super) fn insert(&self, key: K, value: V, size: usize) {
        if size > self.max_bytes {
            return;
        }
        let mut state = self.lock();
        if state
            .entries
            .iter()
            .any(|(candidate, ..)| *candidate == key)
        {
            return;
        }
        state.entries.push_back((key, value, size));
        state.bytes = state.bytes.saturating_add(size);
        while state.entries.len() > self.max_entries || state.bytes > self.max_bytes {
            if let Some((_, _, evicted)) = state.entries.pop_front() {
                state.bytes = state.bytes.saturating_sub(evicted);
            }
        }
    }
}

pub(super) struct Inflight<K> {
    active: Arc<Mutex<HashMap<K, watch::Sender<bool>>>>,
}

impl<K> Default for Inflight<K> {
    fn default() -> Self {
        Self {
            active: Arc::default(),
        }
    }
}

pub(super) enum InflightSlot<K: Eq + Hash> {
    Wait(watch::Receiver<bool>),
    Lead(InflightGuard<K>),
}

pub(super) struct InflightGuard<K: Eq + Hash> {
    active: Arc<Mutex<HashMap<K, watch::Sender<bool>>>>,
    key: Option<K>,
    done: watch::Sender<bool>,
}

impl<K: Eq + Hash> Drop for InflightGuard<K> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            active.remove(&key);
        }
        self.done.send_replace(true);
    }
}

impl<K: Clone + Eq + Hash> Inflight<K> {
    pub(super) fn acquire(&self, key: K) -> InflightSlot<K> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tx) = active.get(&key) {
            return InflightSlot::Wait(tx.subscribe());
        }
        let (tx, _rx) = watch::channel(false);
        active.insert(key.clone(), tx.clone());
        InflightSlot::Lead(InflightGuard {
            active: Arc::clone(&self.active),
            key: Some(key),
            done: tx,
        })
    }
}
