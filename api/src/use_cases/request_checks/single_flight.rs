use scope_domain::{repository::RepoRecord, requests::Request};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

type Key = (String, String, String);
type Slot = Arc<tokio::sync::Mutex<()>>;

#[derive(Default)]
pub(crate) struct CheckRefreshes(Mutex<HashMap<Key, Slot>>);

impl CheckRefreshes {
    pub(super) fn slot(&self, repo: &RepoRecord, request: &Request) -> Slot {
        let head_oid = request.head_oid().unwrap_or_default().to_string();
        let key = (repo.id.clone(), request.id.clone(), head_oid);
        let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slots.retain(|_, slot| Arc::strong_count(slot) > 1);
        slots.entry(key).or_default().clone()
    }

    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        let slots = {
            let slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            slots.values().cloned().collect::<Vec<_>>()
        };
        for slot in slots {
            drop(slot.lock().await);
        }
    }
}
