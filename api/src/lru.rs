use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

pub(crate) struct Lru<K, V> {
    max_bytes: usize,
    max_entries: usize,
    entries: Mutex<VecDeque<Entry<K, V>>>,
}

struct Entry<K, V> {
    key: K,
    value: Arc<V>,
    bytes: usize,
    used: Instant,
}

impl<K: Eq, V> Lru<K, V> {
    pub(crate) fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            max_bytes,
            max_entries,
            entries: Mutex::default(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, VecDeque<Entry<K, V>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn get(&self, key: &K) -> Option<Arc<V>> {
        let mut entries = self.entries();
        let position = entries.iter().position(|entry| &entry.key == key)?;
        let mut entry = entries.remove(position)?;
        entry.used = Instant::now();
        let value = entry.value.clone();
        entries.push_back(entry);
        Some(value)
    }

    pub(crate) fn insert(&self, key: K, value: Arc<V>, bytes: usize) {
        let bytes = bytes + size_of::<Entry<K, V>>() + size_of::<V>();
        if bytes > self.max_bytes {
            return;
        }
        let mut entries = self.entries();
        entries.retain(|entry| entry.key != key);
        entries.push_back(Entry {
            key,
            value,
            bytes,
            used: Instant::now(),
        });
        let mut total: usize = entries.iter().map(|entry| entry.bytes).sum();
        while total > self.max_bytes || entries.len() > self.max_entries {
            if let Some(entry) = entries.pop_front() {
                total -= entry.bytes;
            }
        }
    }

    pub(crate) fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        self.entries()
            .iter()
            .map(|entry| entry.key.clone())
            .collect()
    }

    pub(crate) fn remove(&self, key: &K) {
        self.entries().retain(|entry| &entry.key != key);
    }

    pub(crate) fn expire(&self, idle: Duration) -> bool {
        let mut entries = self.entries();
        while entries
            .front()
            .is_some_and(|entry| entry.used.elapsed() >= idle)
        {
            entries.pop_front();
        }
        !entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_value_evicts_multiple_entries_but_an_oversized_value_bypasses_the_cache() {
        let cache = Lru::new(400, 64);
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
        assert!(cache.expire(Duration::from_secs(60)));
        cache.remove(&1);
        assert!(cache.get(&1).is_none());
        assert!(!cache.expire(Duration::ZERO));
        assert!(cache.get(&4).is_none());
    }
}
