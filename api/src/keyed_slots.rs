use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, PoisonError, Weak},
};
use tokio::sync::Semaphore;

pub(crate) struct KeyedSlots<K> {
    slots_per_key: usize,
    keys: Mutex<HashMap<K, Weak<Semaphore>>>,
}

impl<K: Eq + Hash> KeyedSlots<K> {
    pub(crate) fn new(slots_per_key: usize) -> Self {
        Self {
            slots_per_key,
            keys: Mutex::default(),
        }
    }

    pub(crate) fn of(&self, key: K) -> Arc<Semaphore> {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = keys.get(&key).and_then(Weak::upgrade) {
            return existing;
        }
        keys.retain(|_, slots| slots.strong_count() > 0);
        let slots = Arc::new(Semaphore::new(self.slots_per_key));
        keys.insert(key, Arc::downgrade(&slots));
        slots
    }
}
