use crate::{lru::Lru, state::AppState};
use scope_dependency_analyzer::file_memory::MAX_FILE_MEMORY_BYTES;
use scope_domain::{
    dependency_graph::{DependencyGraph, DependencyGraphDiff},
    repository::RepositoryIncarnation,
};
use scope_postgres::db::DependencyGraphCacheKey;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

const MAX_ENTRIES: usize = 64;
const EXTRACTOR_MAP_ENTRY_BYTES: usize = 1024;
const GRAPH_BYTES: usize = 64 * 1024 * 1024;
const DIFF_BYTES: usize = 16 * 1024 * 1024;
const FILE_FINDINGS_BYTES: usize = 64 * 1024 * 1024;
const UNUSED_FILE_FINDINGS_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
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
    file_findings: Lru<RepositoryIncarnation, Vec<u8>>,
}

impl Default for DependencyCache {
    fn default() -> Self {
        Self {
            graphs: Lru::new(GRAPH_BYTES, MAX_ENTRIES),
            diffs: Lru::new(DIFF_BYTES, MAX_ENTRIES),
            diff_locks: Default::default(),
            file_findings: Lru::new(FILE_FINDINGS_BYTES, MAX_ENTRIES),
        }
    }
}

impl DependencyCache {
    pub(crate) fn file_findings(&self, project: &RepositoryIncarnation) -> Option<Arc<Vec<u8>>> {
        self.file_findings.get(project)
    }

    pub(crate) fn keep_file_findings(&self, project: &RepositoryIncarnation, learned: Vec<u8>) {
        if learned.len() <= MAX_FILE_MEMORY_BYTES {
            let bytes = learned.capacity();
            self.file_findings
                .insert(project.clone(), Arc::new(learned), bytes);
        }
    }

    pub(super) fn forget_file_findings(&self, project: &RepositoryIncarnation) {
        self.file_findings.remove(project);
    }

    pub(super) fn forget_unused_file_findings(&self) {
        self.file_findings.expire(UNUSED_FILE_FINDINGS_LIFETIME);
    }

    pub(super) async fn forget_deleted(&self, state: &AppState) {
        for project in self.file_findings.keys() {
            if let Ok(found) = state.repository_incarnation(project.repository_id()).await
                && found.as_ref() != Some(&project)
            {
                self.forget_file_findings(&project);
            }
        }
    }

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

    #[test]
    fn what_is_known_about_files_stays_with_their_project_and_within_its_limit() {
        let cache = DependencyCache::default();
        let project = |id, incarnation| RepositoryIncarnation::new(id, incarnation).unwrap();
        let first = project("lab/one", "first");
        cache.keep_file_findings(&first, vec![1; 8]);
        cache.keep_file_findings(&first, vec![2; MAX_FILE_MEMORY_BYTES + 1]);

        assert_eq!(cache.file_findings(&first).as_deref(), Some(&vec![1; 8]));
        for other in [
            project("lab/two", "first"),
            project("lab/one", "created again"),
        ] {
            assert!(cache.file_findings(&other).is_none());
        }
    }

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
}
