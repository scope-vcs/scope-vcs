use scope_domain::dependency_graph::DependencyGraph;
use scope_postgres::db::DependencyGraphCacheKey;
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const DEFAULT_CAPACITY: usize = 64;

pub(crate) struct DependencyGraphCache {
    capacity: usize,
    entries: Mutex<Entries>,
}

#[derive(Default)]
struct Entries {
    clock: u64,
    graphs: HashMap<DependencyGraphCacheKey, CachedGraph>,
}

struct CachedGraph {
    graph: Arc<DependencyGraph>,
    last_used: u64,
}

impl Entries {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn evict_least_recently_used(&mut self) {
        let oldest = self
            .graphs
            .iter()
            .min_by_key(|(_, cached)| cached.last_used)
            .map(|(key, _)| key.clone());
        if let Some(oldest) = oldest {
            self.graphs.remove(&oldest);
        }
    }
}

impl Default for DependencyGraphCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }
}

impl DependencyGraphCache {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: Mutex::default(),
        }
    }

    pub(crate) fn get(&self, key: &DependencyGraphCacheKey) -> Option<Arc<DependencyGraph>> {
        let mut entries = self.entries();
        let now = entries.tick();
        let cached = entries.graphs.get_mut(key)?;
        cached.last_used = now;
        Some(cached.graph.clone())
    }

    pub(crate) fn insert(&self, key: DependencyGraphCacheKey, graph: Arc<DependencyGraph>) {
        let mut entries = self.entries();
        let last_used = entries.tick();
        if !entries.graphs.contains_key(&key) && entries.graphs.len() >= self.capacity {
            entries.evict_least_recently_used();
        }
        entries.graphs.insert(key, CachedGraph { graph, last_used });
    }

    pub(crate) async fn load_or_fetch<F, Fut, E>(
        &self,
        key: &DependencyGraphCacheKey,
        fetch: F,
    ) -> Result<Option<Arc<DependencyGraph>>, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Option<DependencyGraph>, E>>,
    {
        if let Some(graph) = self.get(key) {
            return Ok(Some(graph));
        }
        let Some(graph) = fetch().await? else {
            return Ok(None);
        };
        let graph = Arc::new(graph);
        self.insert(key.clone(), graph.clone());
        Ok(Some(graph))
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::dependency_analysis::ExtractorVersions;
    use std::convert::Infallible;

    fn key(head_oid: &str) -> DependencyGraphCacheKey {
        DependencyGraphCacheKey {
            repo_id: "repo".into(),
            incarnation_id: "incarnation".into(),
            view_id: "full".into(),
            view_manifest_hash: format!("manifest-{head_oid}"),
            extractor_versions_key: "js-ts".into(),
            head_oid: head_oid.into(),
        }
    }

    fn empty_graph(commit_oid: &str) -> DependencyGraph {
        DependencyGraph::from_parts(
            commit_oid,
            ExtractorVersions::js_ts_default(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    }

    fn graph(commit_oid: &str) -> Arc<DependencyGraph> {
        Arc::new(empty_graph(commit_oid))
    }

    fn cache(capacity: usize) -> DependencyGraphCache {
        DependencyGraphCache::with_capacity(capacity)
    }

    #[test]
    fn returns_inserted_graphs_and_misses_unknown_keys() {
        let cache = cache(2);
        let stored = graph("a");
        cache.insert(key("a"), stored.clone());
        assert!(Arc::ptr_eq(&cache.get(&key("a")).unwrap(), &stored));
        assert!(cache.get(&key("b")).is_none());
    }

    #[test]
    fn evicts_the_least_recently_used_graph_at_capacity() {
        let cache = cache(2);
        cache.insert(key("a"), graph("a"));
        cache.insert(key("b"), graph("b"));
        assert!(cache.get(&key("a")).is_some());
        cache.insert(key("c"), graph("c"));
        assert!(cache.get(&key("a")).is_some());
        assert!(cache.get(&key("b")).is_none());
        assert!(cache.get(&key("c")).is_some());
        cache.insert(key("c"), graph("c2"));
        assert!(cache.get(&key("a")).is_some());
        assert_eq!(cache.get(&key("c")).unwrap().commit_oid, "c2");
    }

    #[test]
    fn default_cache_holds_sixty_four_graphs() {
        let cache = DependencyGraphCache::default();
        for index in 0..=64 {
            cache.insert(key(&index.to_string()), graph(&index.to_string()));
        }
        assert!(cache.get(&key("0")).is_none());
        assert!((1..=64).all(|index| cache.get(&key(&index.to_string())).is_some()));
    }

    #[test]
    fn recovers_from_a_poisoned_lock() {
        let shared = Arc::new(cache(1));
        let poisoner = shared.clone();
        let poisoned = std::thread::spawn(move || {
            let _guard = poisoner.entries.lock().unwrap();
            panic!("poison the cache lock");
        })
        .join();
        assert!(poisoned.is_err());
        assert!(shared.entries.is_poisoned());
        shared.insert(key("a"), graph("a"));
        assert!(shared.get(&key("a")).is_some());
    }

    #[tokio::test]
    async fn load_or_fetch_only_fetches_on_a_miss_and_skips_missing_graphs() {
        let cache = cache(2);
        let fetched = cache
            .load_or_fetch(&key("a"), || async { Ok::<_, Infallible>(None) })
            .await
            .unwrap();
        assert!(fetched.is_none());
        assert!(cache.get(&key("a")).is_none());

        let first = cache
            .load_or_fetch(&key("a"), || async {
                Ok::<_, Infallible>(Some(empty_graph("a")))
            })
            .await
            .unwrap()
            .unwrap();
        let second = cache
            .load_or_fetch(&key("a"), || async {
                Err::<Option<DependencyGraph>, _>("must not fetch a cached graph")
            })
            .await
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
