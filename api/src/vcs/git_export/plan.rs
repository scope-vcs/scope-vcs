use super::{
    Anchor, Anchors, Blobs, Chain, Content, Edit, MAIN_GIT_REF, MAX_EXPORT_CHANGES, MainAnchor,
    Plan, Planned, RequestTip, SNAPSHOT_MESSAGE, Tree, ZoneSeqs,
};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{
        access::NativeRepo,
        read::{Credit, credit},
    },
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{
    NativeChange, NativeExportSnapshot, NativeReplayLimits, native_state_key,
};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry};
use std::collections::BTreeMap;

const MAX_REPLAY: NativeReplayLimits = NativeReplayLimits {
    changes: 16 * 1024,
    files_per_zone: 100_000,
    message_bytes: 16 * 1024 * 1024,
};

pub(super) struct RequestContext<'a> {
    pub(super) plan: &'a mut Plan,
    pub(super) snapshot: &'a NativeExportSnapshot,
    pub(super) anchors: &'a Anchors,
    pub(super) trees: BTreeMap<String, Option<Tree>>,
}

enum Parent {
    Commit(Option<usize>),
    Snapshot(Planned),
    Request(String),
}

pub(super) struct PlannedRequest {
    git_ref: String,
    base: Parent,
    tip: Planned,
    pub(super) blobs: Blobs,
}

impl PlannedRequest {
    pub(super) fn sizes(&self) -> BTreeMap<ObjectId, u64> {
        let snapshot = match &self.base {
            Parent::Snapshot(base) => Some(base.content.entries()),
            Parent::Commit(_) | Parent::Request(_) => None,
        };
        snapshot
            .into_iter()
            .flatten()
            .chain(self.tip.content.entries())
            .filter(|entry| !self.blobs.contains_key(&entry.object_id))
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect()
    }

    pub(super) fn append_to(self, plan: &mut Plan, extra: &mut Blobs) {
        extra.extend(self.blobs);
        let parent = match self.base {
            Parent::Commit(parent) => parent,
            Parent::Snapshot(base) => Some(plan.push(base)),
            Parent::Request(git_ref) => plan
                .request_tips
                .iter()
                .find(|(planned, _)| *planned == git_ref)
                .map(|(_, index)| *index),
        };
        let index = plan.push(Planned { parent, ..self.tip });
        plan.request_tips.push((self.git_ref, index));
    }
}

pub(super) fn edit(op: &DeltaOp) -> Edit {
    match op {
        DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        } => (
            path.clone(),
            Some(ZoneEntry {
                path: path.clone(),
                mode: *mode,
                object_id: *object_id,
                size_bytes: *size_bytes,
            }),
        ),
        DeltaOp::Delete { path } => (path.clone(), None),
    }
}

pub(super) fn visible_edits<'a>(
    repo: &NativeRepo,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a Vec<DeltaOp>)>,
) -> Vec<Edit> {
    zones
        .into_iter()
        .flat_map(|(zone, ops)| {
            ops.iter()
                .filter(move |op| repo.shows(zone, op.path()))
                .map(edit)
        })
        .collect()
}

fn visible_tree<'a>(
    repo: &NativeRepo,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a Vec<ZoneEntry>)>,
) -> Tree {
    zones
        .into_iter()
        .flat_map(|(zone, entries)| {
            entries
                .iter()
                .filter(move |entry| repo.shows(zone, &entry.path))
        })
        .map(|entry| (entry.path.clone(), entry.clone()))
        .collect()
}

fn advance(repo: &NativeRepo, seqs: &mut ZoneSeqs, change: &NativeChange) -> Vec<Edit> {
    for zone in &change.zones {
        seqs.insert(zone.zone.clone(), zone.zone_seq);
    }
    visible_edits(
        repo,
        change.zones.iter().map(|zone| (&zone.zone, &zone.ops)),
    )
}

fn apply(tree: &mut Tree, edits: &[Edit]) {
    for (path, entry) in edits {
        match entry {
            Some(entry) => tree.insert(path.clone(), entry.clone()),
            None => tree.remove(path),
        };
    }
}

pub(super) fn snapshot_commit(git_ref: &str, tree: Tree) -> Planned {
    Planned {
        git_ref: git_ref.to_string(),
        parent: None,
        author: String::new(),
        time: 0,
        message: SNAPSHOT_MESSAGE.to_string(),
        content: Content::Full(tree),
    }
}

pub(super) fn existing_commit(git_ref: &str, anchor: &Anchor, tree: Option<Tree>) -> Planned {
    Planned {
        git_ref: git_ref.to_string(),
        parent: None,
        author: String::new(),
        time: 0,
        message: String::new(),
        content: Content::Existing(
            anchor.clone(),
            tree.map(|tree| Box::new(Content::Full(tree))),
        ),
    }
}

fn chained<'a>(plan: &Plan, chain: &'a Chain, seqs: &ZoneSeqs) -> Option<&'a Anchor> {
    let tip = plan.main_tip?;
    let Content::Existing(previous, _) = &plan.commits[tip].content else {
        return None;
    };
    chain
        .get(&native_state_key(seqs))
        .filter(|found| found.first_parent() == Some(previous.oid.as_str()))
}

pub(super) fn normalized(repo: &NativeRepo, seqs: &ZoneSeqs) -> ZoneSeqs {
    repo.zones
        .iter()
        .map(|zone| (zone.clone(), seqs.get(zone).copied().unwrap_or(0)))
        .collect()
}

fn base_seqs(snapshot: &NativeExportSnapshot) -> ZoneSeqs {
    snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.base_seq))
        .collect()
}

fn base_tree(repo: &NativeRepo, snapshot: &NativeExportSnapshot) -> Tree {
    let entries = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone, &export.base_entries));
    visible_tree(repo, entries)
}

pub(super) fn replayable(snapshot: &NativeExportSnapshot, anchor: &MainAnchor) -> bool {
    anchor
        .seqs
        .iter()
        .all(|(zone, seq)| *seq == 0 || snapshot.zones.contains_key(zone))
        && snapshot
            .zones
            .iter()
            .all(|(zone, export)| export.base_seq == anchor.seqs.get(zone).copied().unwrap_or(0))
}

pub(super) fn plan_main(repo: &NativeRepo, snapshot: &NativeExportSnapshot) -> Plan {
    let mut plan = Plan::default();
    if snapshot.zones.values().any(|export| export.base_seq > 0) {
        plan.main_tip = Some(plan.push(snapshot_commit(MAIN_GIT_REF, base_tree(repo, snapshot))));
    }
    extend_main(repo, snapshot, plan, (None, 0, &Chain::new()))
}

pub(super) async fn replay_published(
    state: &AppState,
    repo: &NativeRepo,
    anchors: &Anchors,
) -> Result<Option<(NativeExportSnapshot, Plan)>, ApiError> {
    let (Some(oldest), Some(latest)) = (anchors.roots.first(), anchors.roots.last()) else {
        return Ok(None);
    };
    let usual = MAX_EXPORT_CHANGES + anchors.chain.len();
    let replayed = replay_from(state, repo, (oldest, anchors), usual).await?;
    if replayed.is_some() {
        return Ok(replayed);
    }
    let store = state.metadata.native_vcs();
    let start = store
        .oldest_replayable_seq(&repo.repo_id, &repo.zones, MAX_REPLAY)
        .await?;
    let heads = store.zone_heads(&repo.repo_id, &repo.zones).await?;
    let retained = |anchor: &&MainAnchor| {
        let seq = |zone| anchor.seqs.get(zone).copied().unwrap_or(0);
        anchor.repo_seq >= start
            && heads
                .iter()
                .all(|(zone, head)| head.history_floor_seq <= seq(zone))
    };
    if let Some(root) = anchors.roots.iter().find(retained) {
        let replayed = replay_from(state, repo, (root, anchors), MAX_REPLAY.changes).await?;
        if replayed.is_some() {
            return Ok(replayed);
        }
    }
    replay_from(state, repo, (latest, anchors), usual).await
}

async fn replay_from(
    state: &AppState,
    repo: &NativeRepo,
    (root, anchors): (&MainAnchor, &Anchors),
    max_changes: usize,
) -> Result<Option<(NativeExportSnapshot, Plan)>, ApiError> {
    let window = (root.repo_seq, max_changes);
    let snapshot = state
        .metadata
        .native_vcs()
        .export_snapshot_since(&repo.repo_id, &repo.zones, window)
        .await?
        .filter(|snapshot| replayable(snapshot, root));
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    let plan = replay_main(repo, &snapshot, (root, anchors));
    Ok(plan.map(|plan| (snapshot, plan)))
}

fn replay_main(
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    (root, anchors): (&MainAnchor, &Anchors),
) -> Option<Plan> {
    let latest_seq = anchors.roots.last()?.repo_seq;
    let unpublished = snapshot
        .changes
        .iter()
        .filter(|change| change.repo_seq > latest_seq);
    if unpublished.count() > MAX_EXPORT_CHANGES + anchors.chain.len() {
        return None;
    }
    let mut plan = Plan::default();
    let tree = base_tree(repo, snapshot);
    let commit = existing_commit(MAIN_GIT_REF, &root.commit, Some(tree.clone()));
    plan.main_tip = Some(plan.push(commit));
    let published = (Some(tree), latest_seq, &anchors.chain);
    let plan = extend_main(repo, snapshot, plan, published);
    let reached = plan
        .states
        .iter()
        .any(|(_, repo_seq, _)| *repo_seq == latest_seq);
    reached.then_some(plan)
}

fn fold(folded: &mut BTreeMap<ScopePath, Option<ZoneEntry>>, edits: Vec<Edit>) {
    let (deletes, upserts) = edits
        .into_iter()
        .partition::<Vec<_>, _>(|(_, entry)| entry.is_none());
    folded.extend(deletes.into_iter().chain(upserts));
}

pub(super) fn extend_main(
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    mut plan: Plan,
    (mut pending, latest_seq, chain): (Option<Tree>, u64, &Chain),
) -> Plan {
    let mut seqs = base_seqs(snapshot);
    let mut folded = BTreeMap::new();
    plan.states
        .push((seqs.clone(), snapshot.since_repo_seq, plan.main_tip));
    for change in &snapshot.changes {
        let edits = advance(repo, &mut seqs, change);
        let edits_len = edits.len();
        fold(&mut folded, edits);
        if !folded.is_empty() {
            let found = chained(&plan, chain, &seqs);
            if found.is_none() && change.repo_seq <= latest_seq {
                continue;
            }
            let edits = std::mem::take(&mut folded).into_iter().collect::<Vec<_>>();
            let content = match (found, pending.take()) {
                (Some(found), mut tree) => {
                    tree.iter_mut().for_each(|tree| apply(tree, &edits));
                    pending = tree;
                    Content::Existing(found.clone(), Some(Box::new(Content::Edits(edits))))
                }
                (None, Some(mut tree)) => {
                    apply(&mut tree, &edits);
                    Content::Full(tree)
                }
                (None, None) => Content::Edits(edits),
            };
            let credit = credit(repo, change, edits_len);
            let commit = Planned {
                git_ref: MAIN_GIT_REF.to_string(),
                parent: plan.main_tip,
                author: credit.author,
                time: credit.time.unwrap_or(0),
                message: credit.message,
                content,
            };
            plan.main_tip = Some(plan.push(commit));
        }
        plan.states
            .push((seqs.clone(), change.repo_seq, plan.main_tip));
    }
    plan
}

pub(super) fn squash_main(
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    (anchor, anchor_tree): (&MainAnchor, Option<Tree>),
) -> Plan {
    let mut tree = base_tree(repo, snapshot);
    let mut seqs = base_seqs(snapshot);
    let mut repo_seq = snapshot.since_repo_seq;
    let mut credits = Vec::new();
    for change in &snapshot.changes {
        let edits = advance(repo, &mut seqs, change);
        apply(&mut tree, &edits);
        repo_seq = change.repo_seq;
        if !edits.is_empty() {
            credits.push(credit(repo, change, edits.len()));
        }
    }
    let unpublished = !credits.is_empty() || anchor_tree.as_ref() != Some(&tree);
    let mut plan = Plan::default();
    let root = plan.push(existing_commit(MAIN_GIT_REF, &anchor.commit, anchor_tree));
    plan.main_tip = Some(root);
    let anchored = normalized(repo, &anchor.seqs);
    plan.states
        .push((anchored.clone(), anchor.repo_seq, plan.main_tip));
    if seqs != anchored && unpublished {
        let credit = match credits.as_slice() {
            [only] if only.time.is_some() => credits.swap_remove(0),
            _ => Credit {
                author: String::new(),
                message: SNAPSHOT_MESSAGE.to_string(),
                time: None,
            },
        };
        let commit = Planned {
            git_ref: MAIN_GIT_REF.to_string(),
            parent: Some(root),
            author: credit.author,
            time: credit.time.unwrap_or(0),
            message: credit.message,
            content: Content::Full(tree),
        };
        plan.main_tip = Some(plan.push(commit));
    }
    if seqs != anchored {
        plan.states.push((seqs, repo_seq, plan.main_tip));
    }
    plan
}

fn pruned_zone(base: &ZoneSeqs, floor: impl Fn(&ZoneId) -> u64) -> Option<(&ZoneId, &u64)> {
    base.iter()
        .find(|(zone, seq)| **seq > 0 && **seq < floor(zone))
}

pub(super) fn is_pruned(repo: &NativeRepo, floors: &ZoneSeqs, base: &ZoneSeqs) -> bool {
    let floor = |zone: &ZoneId| floors.get(zone).copied().unwrap_or(0);
    pruned_zone(&normalized(repo, base), floor).is_some()
}

pub(super) async fn tree_at(
    state: &AppState,
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    (git_ref, base): (&str, &ZoneSeqs),
) -> Result<Option<Tree>, ApiError> {
    let floor = |zone: &ZoneId| {
        snapshot
            .zones
            .get(zone)
            .map_or(0, |export| export.head.history_floor_seq)
    };
    if let Some((zone, seq)) = pruned_zone(base, floor) {
        tracing::warn!(
            git_ref,
            %zone,
            seq,
            "the base history of a Git ref was pruned"
        );
        return Ok(None);
    }
    let store = state.metadata.native_vcs();
    let mut entries = BTreeMap::new();
    for (zone, seq) in base.iter().filter(|(_, seq)| **seq > 0) {
        let at = store.zone_entries_at(&repo.repo_id, zone, *seq).await?;
        entries.insert(zone.clone(), at);
    }
    Ok(Some(visible_tree(repo, &entries)))
}

pub(super) async fn plan_request(
    state: &AppState,
    repo: &NativeRepo,
    context: &mut RequestContext<'_>,
    tip: &RequestTip,
    stacked_on: Option<&RequestTip>,
) -> Result<Option<PlannedRequest>, ApiError> {
    let git_ref = tip.git_ref.as_str();
    let commit = |base, content| PlannedRequest {
        git_ref: git_ref.to_string(),
        base,
        tip: Planned {
            git_ref: git_ref.to_string(),
            parent: None,
            author: tip.author_id.clone(),
            time: tip.created_at(),
            message: tip.revision.message.clone(),
            content,
        },
        blobs: tip.blobs.clone(),
    };
    if let Some(parent) = stacked_on
        && tip.base() == parent.base()
        && tip.revision.base_ops == parent.revision.tree_ops()
    {
        let edits = visible_edits(repo, &tip.revision.zone_ops);
        return Ok(Some(commit(
            Parent::Request(parent.git_ref.clone()),
            Content::Edits(edits),
        )));
    }

    let base = normalized(repo, tip.base());
    let plan = &context.plan;
    let parent = plan.base_of(&base);
    let tree = if stacked_on.is_some()
        || parent.is_none_or(|p| plan.is_existing(p) && !plan.rebuilds(p))
    {
        let key = native_state_key(&base);
        let trees = &mut context.trees;
        if !trees.contains_key(&key) {
            let tree = tree_at(state, repo, context.snapshot, (git_ref, &base)).await?;
            trees.insert(key.clone(), tree);
        }
        let Some(tree) = trees.get(&key).cloned().flatten() else {
            return Ok(None);
        };
        Some(tree)
    } else {
        None
    };
    let (base, tree) = if let Some(parent) = stacked_on {
        (Parent::Request(parent.git_ref.clone()), tree)
    } else if let Some(parent) = parent {
        (Parent::Commit(parent), tree)
    } else if let Some(anchor) = context.anchors.exact.get(&native_state_key(&base)) {
        (
            Parent::Snapshot(existing_commit(git_ref, anchor, tree.clone())),
            tree,
        )
    } else {
        (
            Parent::Snapshot(snapshot_commit(git_ref, tree.unwrap_or_default())),
            None,
        )
    };
    let edits = visible_edits(repo, &tip.revision.tree_ops());
    let content = match tree {
        Some(mut tree) => {
            apply(&mut tree, &edits);
            Content::Full(tree)
        }
        None => Content::Edits(edits),
    };
    Ok(Some(commit(base, content)))
}
