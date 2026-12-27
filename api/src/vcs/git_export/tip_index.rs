use super::{Anchor, Content, Planned, RequestTip, fast_import, stack_depth, starts::KnownStarts};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{access::NativeRepo, keyed_locks::KeyedLocks},
};
use scope_postgres::db::{NativeRequestGitTip, NativeRequestTipScope};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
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

fn size(commit: &Anchor) -> usize {
    commit.object.len() + ENTRY_OVERHEAD_BYTES
}

#[derive(Default)]
pub(crate) struct TipIndex {
    entries: Mutex<Entries>,
    building: KeyedLocks,
    pub(super) starts: KnownStarts,
}

pub(super) struct Listed {
    pub(super) request_id: String,
    pub(super) revision_id: String,
    pub(super) parent_oid: String,
}

pub(in crate::vcs) struct RecentRequest {
    pub(super) revision_id: String,
    pub(super) parent_oid: String,
    pub(super) commit: Anchor,
}

pub(super) struct TipParents<'a> {
    pub(super) repo: &'a NativeRepo,
    pub(super) handles: &'a BTreeMap<String, String>,
    pub(super) base_oids: &'a BTreeMap<String, String>,
}

impl TipParents<'_> {
    pub(super) fn commit(&self, tip: &RequestTip, parent_oid: &str, tree: &str) -> Anchor {
        let commit = Planned {
            git_ref: tip.git_ref.clone(),
            parent: None,
            author: self
                .handles
                .get(&tip.author_id)
                .cloned()
                .unwrap_or_default(),
            time: tip.created_at(),
            message: tip.revision.message.clone(),
            content: Content::Edits(Vec::new()),
        };
        fast_import::commit_anchor(&commit, parent_oid, tree)
    }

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

    fn resolve(&self, parents: &TipParents<'_>, tips: &[RequestTip]) -> BTreeMap<String, Anchor> {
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

    fn listed(&self, repo: &NativeRepo, oid: &str) -> Option<Listed> {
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

    pub(super) fn recent(&self, repo: &NativeRepo, oid: &str) -> Option<RecentRequest> {
        let Listed {
            revision_id,
            parent_oid,
            ..
        } = self.listed(repo, oid)?;
        let entries = self.entries();
        let commit = entries.commits.get(entries.by_oid.get(oid)?)?.clone();
        Some(RecentRequest {
            revision_id,
            parent_oid,
            commit,
        })
    }

    fn remember(&self, parents: &TipParents<'_>, tip: &RequestTip, commit: Anchor) {
        let Some(parent_oid) = commit.first_parent() else {
            return;
        };
        let key = parents.key(tip, parent_oid);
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
    fn forget(&self, revision_ids: &[String], oids: &[String]) {
        let mut entries = self.entries();
        for oid in oids {
            let known = entries.by_oid.get(oid).cloned();
            let Some(key) = known.filter(|key| revision_ids.contains(&key.revision_id)) else {
                continue;
            };
            entries.by_oid.remove(oid);
            entries.order.retain(|kept| *kept != key);
            if let Some(commit) = entries.commits.remove(&key) {
                entries.bytes = entries.bytes.saturating_sub(size(&commit));
            }
        }
    }
}

impl NativeRepo {
    fn request_tip_scope(&self) -> NativeRequestTipScope<'_> {
        NativeRequestTipScope {
            repo_id: &self.repo_id,
            incarnation_id: &self.incarnation_id,
            view_id: self.view.as_str(),
            policy_digest: &self.policy_digest,
        }
    }
}

pub(super) async fn resolve(
    state: &AppState,
    parents: &TipParents<'_>,
    tips: &[RequestTip],
) -> Result<BTreeMap<String, Anchor>, ApiError> {
    let index = &state.request_tips;
    let known = index.resolve(parents, tips);
    let missing = tips
        .iter()
        .filter(|tip| !known.contains_key(&tip.revision.request_id))
        .map(|tip| (tip.revision.revision_id.as_str(), tip))
        .collect::<BTreeMap<_, _>>();
    if missing.is_empty() {
        return Ok(known);
    }
    let revision_ids = missing.keys().map(|id| (*id).to_string()).collect();
    let stored = state
        .metadata
        .native_vcs()
        .request_git_tips(parents.repo.request_tip_scope(), revision_ids)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "saved request commits could not be read; rebuilding them");
            Vec::new()
        });
    if stored.is_empty() {
        return Ok(known);
    }
    for stored in stored {
        let Some(tip) = missing.get(stored.revision_id.as_str()) else {
            continue;
        };
        let commit = parents.commit(tip, &stored.parent_oid, &stored.tree_oid);
        let author_kept_their_handle = commit.oid == stored.git_oid;
        if author_kept_their_handle {
            index.remember(parents, tip, commit);
        }
    }
    Ok(index.resolve(parents, tips))
}

pub(super) async fn remember(
    state: &AppState,
    parents: &TipParents<'_>,
    commits: Vec<(&RequestTip, Anchor)>,
) {
    let mut built = Vec::new();
    for (tip, commit) in commits {
        if let (Some(parent_oid), Some(tree_oid)) = (commit.first_parent(), commit.tree()) {
            built.push(NativeRequestGitTip {
                revision_id: tip.revision.revision_id.clone(),
                git_oid: commit.oid.clone(),
                parent_oid: parent_oid.to_string(),
                tree_oid: tree_oid.to_string(),
            });
        }
        state.request_tips.remember(parents, tip, commit);
    }
    if built.is_empty() {
        return;
    }
    let recorded = state
        .metadata
        .native_vcs()
        .record_request_git_tips(parents.repo.request_tip_scope(), built)
        .await;
    if let Err(error) = recorded {
        tracing::warn!(
            %error,
            "request commits were not saved; the first ref listing after a restart rebuilds them"
        );
    }
}

pub(super) async fn listed(
    state: &AppState,
    repo: &NativeRepo,
    oid: &str,
) -> Result<Option<Listed>, ApiError> {
    if let Some(listed) = state.request_tips.listed(repo, oid) {
        return Ok(Some(listed));
    }
    let stored = state
        .metadata
        .native_vcs()
        .request_git_tip_by_oid(repo.request_tip_scope(), oid)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "a saved request commit could not be looked up");
            None
        });
    Ok(stored.map(|(request_id, tip)| Listed {
        request_id,
        revision_id: tip.revision_id,
        parent_oid: tip.parent_oid,
    }))
}

pub(in crate::vcs) async fn forget_unfetchable(
    state: &AppState,
    repo: &NativeRepo,
    wants: &BTreeSet<String>,
    exported: &super::ExportedRepo,
) {
    let built = exported.ref_heads.values().collect::<BTreeSet<_>>();
    let unfetchable = wants
        .iter()
        .filter(|oid| !built.contains(oid) && !exported.commit_seqs.contains_key(*oid))
        .cloned()
        .collect::<Vec<_>>();
    let revision_ids = exported
        .request_tips
        .values()
        .map(|tip| tip.revision_id.clone())
        .collect::<Vec<_>>();
    if unfetchable.is_empty() || revision_ids.is_empty() {
        return;
    }
    state.request_tips.forget(&revision_ids, &unfetchable);
    let forgotten = state
        .metadata
        .native_vcs()
        .forget_request_git_tips(repo.request_tip_scope(), (revision_ids, unfetchable))
        .await;
    if let Err(error) = forgotten {
        tracing::warn!(%error, "saved request commits that cannot be built were not removed");
    }
}
