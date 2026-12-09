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
