use super::{Anchor, RequestTip, stack_depth};
use crate::vcs::{access::NativeRepo, keyed_locks::KeyedLocks};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const ENTRY_OVERHEAD_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TipKey {
    repo_id: String,
    incarnation_id: String,
    view: String,
    policy_digest: String,
    request_id: String,
    revision_id: String,
    parent_oid: String,
    author: String,
}

#[derive(Default)]
struct Entries {
    commits: HashMap<TipKey, Anchor>,
    by_oid: HashMap<String, TipKey>,
    order: VecDeque<TipKey>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct TipIndex {
    entries: Mutex<Entries>,
    building: KeyedLocks,
}

pub(super) struct Listed {
    pub(super) request_id: String,
    pub(super) revision_id: String,
    pub(super) parent_oid: String,
}

pub(super) struct TipParents<'a> {
    pub(super) repo: &'a NativeRepo,
    pub(super) handles: &'a BTreeMap<String, String>,
    pub(super) base_oids: &'a BTreeMap<String, String>,
}

impl TipParents<'_> {
    fn key(&self, tip: &RequestTip, parent_oid: &str) -> TipKey {
        TipKey {
            repo_id: self.repo.repo_id.clone(),
            incarnation_id: self.repo.incarnation_id.clone(),
            view: self.repo.view.as_str().to_string(),
            policy_digest: self.repo.policy_digest.clone(),
            request_id: tip.revision.request_id.clone(),
            revision_id: tip.revision.revision_id.clone(),
            parent_oid: parent_oid.to_string(),
            author: self
                .handles
                .get(&tip.author_id)
                .cloned()
                .unwrap_or_default(),
        }
    }
}

impl TipIndex {
    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn building(&self, repo: &NativeRepo) -> Arc<tokio::sync::Mutex<()>> {
        self.building.get(&format!(
            "{}/{}/{}",
            repo.repo_id,
            repo.incarnation_id,
            repo.view.as_str()
        ))
    }

    pub(super) fn resolve(
        &self,
        parents: &TipParents<'_>,
        tips: &[RequestTip],
    ) -> BTreeMap<String, Anchor> {
        let mut ordered = tips.iter().collect::<Vec<_>>();
        ordered.sort_by_cached_key(|tip| stack_depth(tip, tips));
        let entries = self.entries();
        let mut known = BTreeMap::<String, Anchor>::new();
        for tip in ordered {
            let parent_oid = match &tip.parent {
                Some(parent) => known.get(parent).map(|parent| &parent.oid),
                None => parents
                    .base_oids
                    .get(&scope_postgres::db::native_state_key(tip.base())),
            };
            let commit = parent_oid
                .and_then(|parent_oid| entries.commits.get(&parents.key(tip, parent_oid)));
            if let Some(commit) = commit {
                known.insert(tip.revision.request_id.clone(), commit.clone());
            }
        }
        known
    }

    pub(super) fn listed(&self, repo: &NativeRepo, oid: &str) -> Option<Listed> {
        let entries = self.entries();
        let key = entries.by_oid.get(oid)?;
        let current = key.repo_id == repo.repo_id
            && key.incarnation_id == repo.incarnation_id
            && key.view == repo.view.as_str()
            && key.policy_digest == repo.policy_digest;
        current.then(|| Listed {
            request_id: key.request_id.clone(),
            revision_id: key.revision_id.clone(),
            parent_oid: key.parent_oid.clone(),
        })
    }

    pub(super) fn remember(&self, parents: &TipParents<'_>, tip: &RequestTip, commit: Anchor) {
        let Some(parent_oid) = commit.first_parent() else {
            return;
        };
        let key = parents.key(tip, parent_oid);
        let size = |commit: &Anchor| commit.object.len() + ENTRY_OVERHEAD_BYTES;
        let mut entries = self.entries();
        if entries.commits.contains_key(&key) {
            return;
        }
        entries.bytes += size(&commit);
        entries.order.push_back(key.clone());
        entries.by_oid.insert(commit.oid.clone(), key.clone());
        entries.commits.insert(key, commit);
        while entries.bytes > MAX_BYTES {
            let Some(oldest) = entries.order.pop_front() else {
                break;
            };
            if let Some(evicted) = entries.commits.remove(&oldest) {
                entries.by_oid.remove(&evicted.oid);
                entries.bytes = entries.bytes.saturating_sub(size(&evicted));
            }
        }
    }
}
