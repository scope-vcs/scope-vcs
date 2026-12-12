use scope_domain::dependency_graph::{DependencyGraph, DependencyGraphDiff};
use scope_postgres::db::DependencyGraphCacheKey;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

const MAX_ENTRIES: usize = 64;
const EXTRACTOR_MAP_ENTRY_BYTES: usize = 1024;
const GRAPH_BYTES: usize = 64 * 1024 * 1024;
const DIFF_BYTES: usize = 16 * 1024 * 1024;
type DiffKey = [u8; 32];

pub(super) enum DiffLookup {
    Hit(Arc<DependencyGraphDiff>),
    Compute(OwnedMutexGuard<()>),
    Busy,
}

pub(crate) struct DependencyCache {
    graphs: Lru<DependencyGraphCacheKey, DependencyGraph>,
    diffs: Lru<DiffKey, DependencyGraphDiff>,
    diff_locks: Mutex<HashMap<DiffKey, Arc<AsyncMutex<()>>>>,
}

impl Default for DependencyCache {
    fn default() -> Self {
        Self {
            graphs: Lru::new(GRAPH_BYTES),
            diffs: Lru::new(DIFF_BYTES),
            diff_locks: Default::default(),
        }
    }
}

impl DependencyCache {
    pub(super) fn graph(&self, key: &DependencyGraphCacheKey) -> Option<Arc<DependencyGraph>> {
        self.graphs.get(key)
    }

    pub(super) fn insert_graph(&self, key: &DependencyGraphCacheKey, graph: &Arc<DependencyGraph>) {
        let bytes = graph_bytes(graph)
            + key.repo_id.len()
            + key.incarnation_id.len()
            + key.view_id.len()
            + key.view_manifest_hash.len()
            + key.extractor_versions_key.len()
            + key.head_oid.len();
        self.graphs.insert(key.clone(), graph.clone(), bytes);
    }

    pub(super) async fn lookup_diff(&self, key: DiffKey) -> DiffLookup {
        if let Some(diff) = self.diffs.get(&key) {
            return DiffLookup::Hit(diff);
        }
        let slot = {
            let mut locks = self
                .diff_locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            if locks.len() >= MAX_ENTRIES && !locks.contains_key(&key) {
                return DiffLookup::Busy;
            }
            locks.entry(key).or_default().clone()
        };
        let guard = slot.lock_owned().await;
        match self.diffs.get(&key) {
            Some(diff) => DiffLookup::Hit(diff),
            None => DiffLookup::Compute(guard),
        }
    }

    pub(super) fn insert_diff(&self, key: DiffKey, diff: &DependencyGraphDiff) {
        let bytes = diff_bytes(diff);
        if bytes <= DIFF_BYTES {
            self.diffs.insert(key, Arc::new(diff.clone()), bytes);
        }
    }
}

struct Lru<K, V> {
    limit: usize,
    entries: Mutex<VecDeque<Entry<K, V>>>,
}

struct Entry<K, V> {
    key: K,
    value: Arc<V>,
    bytes: usize,
}

impl<K: Eq, V> Lru<K, V> {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: Mutex::default(),
        }
    }

    fn get(&self, key: &K) -> Option<Arc<V>> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let position = entries.iter().position(|entry| &entry.key == key)?;
        let entry = entries.remove(position)?;
        let value = entry.value.clone();
        entries.push_back(entry);
        Some(value)
    }

    fn insert(&self, key: K, value: Arc<V>, bytes: usize) {
        let bytes = bytes + size_of::<Entry<K, V>>() + size_of::<V>();
        if bytes > self.limit {
            return;
        }
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|entry| entry.key != key);
        entries.push_back(Entry { key, value, bytes });
        let mut total: usize = entries.iter().map(|entry| entry.bytes).sum();
        while total > self.limit || entries.len() > MAX_ENTRIES {
            if let Some(entry) = entries.pop_front() {
                total -= entry.bytes;
            }
        }
    }
}

fn allocation<T>(values: &Vec<T>) -> usize {
    values.capacity() * size_of::<T>()
}

fn graph_bytes(graph: &DependencyGraph) -> usize {
    let versions = &graph.extractor_versions;
    graph.commit_oid.capacity()
        + versions
            .extractors()
            .map(|name| {
                EXTRACTOR_MAP_ENTRY_BYTES + name.len() + versions.get(name).map_or(0, str::len)
            })
            .sum::<usize>()
        + allocation(&graph.nodes)
        + graph
            .nodes
            .iter()
            .map(|node| node.key.capacity() + node.language.as_ref().map_or(0, String::capacity))
            .sum::<usize>()
        + allocation(&graph.forward_offsets)
        + allocation(&graph.forward_targets)
        + allocation(&graph.forward_kinds)
        + allocation(&graph.forward_precisions)
        + allocation(&graph.reverse_offsets)
        + allocation(&graph.reverse_targets)
        + allocation(&graph.reverse_kinds)
        + allocation(&graph.reverse_precisions)
        + allocation(&graph.gaps)
        + graph
            .gaps
            .iter()
            .map(|gap| gap.path.capacity() + gap.reason.capacity())
            .sum::<usize>()
        + allocation(&graph.roots)
        + graph
            .roots
            .iter()
            .map(|root| root.path.capacity() + root.source.capacity())
            .sum::<usize>()
}

fn diff_bytes(diff: &DependencyGraphDiff) -> usize {
    diff.base_commit_oid.len()
        + diff.head_commit_oid.len()
        + allocation(&diff.added_edges)
        + allocation(&diff.removed_edges)
        + diff
            .added_edges
            .iter()
            .chain(&diff.removed_edges)
            .map(|edge| edge.source_key.len() + edge.target_key.len())
            .sum::<usize>()
        + allocation(&diff.new_crossings)
        + allocation(&diff.resolved_crossings)
        + diff
            .new_crossings
            .iter()
            .chain(&diff.resolved_crossings)
            .map(|finding| {
                finding.source_path.len()
                    + finding.target_path.len()
                    + finding.source_label.as_str().len()
                    + finding.target_label.as_str().len()
                    + allocation(&finding.exposed_views)
                    + finding
                        .exposed_views
                        .iter()
                        .map(|view| view.as_str().len())
                        .sum::<usize>()
            })
            .sum::<usize>()
        + allocation(&diff.newly_unreferenced_files)
        + diff
            .newly_unreferenced_files
            .iter()
            .map(String::len)
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_cancelled_diff_releases_its_waiter_without_blocking_other_keys() {
        use futures_util::FutureExt as _;
        let cache = DependencyCache::default();
        let key = [0; 32];
        let DiffLookup::Compute(leader) = cache.lookup_diff(key).await else {
            panic!("expected a cold diff");
        };
        let mut waiting = std::pin::pin!(cache.lookup_diff(key));
        assert!(waiting.as_mut().now_or_never().is_none());
        let mut other = key;
        other[1] = 1;
        assert!(matches!(
            cache.lookup_diff(other).now_or_never(),
            Some(DiffLookup::Compute(_))
        ));
        drop(leader);
        assert!(matches!(
            waiting.now_or_never(),
            Some(DiffLookup::Compute(_))
        ));
    }

    #[tokio::test]
    async fn waiting_readers_share_the_completed_diff() {
        let cache = DependencyCache::default();
        let key = [0; 32];
        let DiffLookup::Compute(leader) = cache.lookup_diff(key).await else {
            panic!("expected a cold diff");
        };
        let mut readers = std::pin::pin!(futures_util::future::join(
            cache.lookup_diff(key),
            cache.lookup_diff(key),
        ));
        assert!(futures_util::poll!(readers.as_mut()).is_pending());
        let diff = DependencyGraphDiff {
            base_commit_oid: "base".into(),
            head_commit_oid: "head".into(),
            added_edges: vec![],
            removed_edges: vec![],
            added_edge_count: 0,
            removed_edge_count: 0,
            new_crossing_count: 0,
            resolved_crossing_count: 0,
            new_crossings: vec![],
            resolved_crossings: vec![],
            newly_unreferenced_files: vec!["unused.ts".into()],
        };
        cache.insert_diff(key, &diff);
        drop(leader);
        let std::task::Poll::Ready((DiffLookup::Hit(first), DiffLookup::Hit(second))) =
            futures_util::poll!(readers.as_mut())
        else {
            panic!("a waiting reader missed the completed diff");
        };
        assert_eq!(*first, diff);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    async fn a_new_diff_can_start_when_one_of_64_computations_finishes() {
        let cache = DependencyCache::default();
        let mut active = Vec::new();
        for id in 0..64 {
            let DiffLookup::Compute(guard) = cache.lookup_diff([id; 32]).await else {
                panic!("computation {id} was refused");
            };
            active.push(guard);
        }
        let next = [64; 32];
        assert!(matches!(cache.lookup_diff(next).await, DiffLookup::Busy));
        drop(active.pop());
        assert!(matches!(
            cache.lookup_diff(next).await,
            DiffLookup::Compute(_)
        ));
    }

    #[test]
    fn a_large_graph_evicts_multiple_entries_but_an_oversized_graph_bypasses_cache() {
        let cache = Lru::new(400);
        for key in 1..=3 {
            cache.insert(key, Arc::new(key), 80);
        }
        assert!(cache.get(&1).is_some());
        cache.insert(4, Arc::new(4), 220);
        cache.insert(5, Arc::new(5), 500);
        assert!(cache.get(&1).is_some());
        assert!(cache.get(&2).is_none());
        assert!(cache.get(&3).is_none());
        assert!(cache.get(&4).is_some());
        assert!(cache.get(&5).is_none());
    }
}
