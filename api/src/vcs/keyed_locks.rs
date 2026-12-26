use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, Weak},
};

type Lock = tokio::sync::Mutex<()>;

#[derive(Default)]
pub(crate) struct KeyedLocks(Mutex<HashMap<String, Weak<Lock>>>);

impl KeyedLocks {
    pub(crate) fn get(&self, key: &str) -> Arc<Lock> {
        let mut locks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(Lock::default());
        locks.insert(key.to_string(), Arc::downgrade(&lock));
        lock
    }
}
