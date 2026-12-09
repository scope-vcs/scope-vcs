use super::{
    Anchor, Anchors, Blobs, Content, Edit, MAIN_GIT_REF, MainAnchor, Plan, Planned, RequestTip,
    SNAPSHOT_AUTHOR, SNAPSHOT_MESSAGE, Tree, ZoneSeqs,
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{NativeChange, NativeExportSnapshot, native_state_key};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry};
use std::collections::BTreeMap;

pub(super) struct PlannedRequest {
    git_ref: String,
    base: Result<Option<usize>, Planned>,
    tip: Planned,
    pub(super) blobs: Blobs,
}

impl PlannedRequest {
    pub(super) fn sizes(&self) -> BTreeMap<ObjectId, u64> {
        let snapshot = self.base.as_ref().err().map(|base| base.content.entries());
        snapshot
            .into_iter()
            .flatten()
            .chain(self.tip.content.entries())
            .filter(|entry| !self.blobs.contains_key(&entry.object_id))
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect()
    }

    pub(super) fn append_to(self, plan: &mut Plan) {
        let parent = match self.base {
            Ok(parent) => parent,
            Err(base) => Some(plan.push(base)),
        };
        let index = plan.push(Planned { parent, ..self.tip });
        plan.request_tips.push((self.git_ref, index));
    }
}

fn visible(repo: &NativeRepo, zone: &ZoneId, path: &ScopePath) -> bool {
    repo.reads_zone(zone)
        && repo
            .repo_config
            .views()
            .shows(&repo.view, path, &repo.repo_config.label_for_path(path))
}

fn edit(op: &DeltaOp) -> Edit {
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

fn visible_edits<'a>(
    repo: &NativeRepo,
    zones: impl IntoIterator<Item = (&'a ZoneId, &'a Vec<DeltaOp>)>,
) -> Vec<Edit> {
    zones
        .into_iter()
        .flat_map(|(zone, ops)| {
            ops.iter()
                .filter(move |op| visible(repo, zone, op.path()))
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
                .filter(move |entry| visible(repo, zone, &entry.path))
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

fn snapshot_commit(git_ref: &str, tree: Tree) -> Planned {
    Planned {
        git_ref: git_ref.to_string(),
        parent: None,
        author: SNAPSHOT_AUTHOR.to_string(),
        time: 0,
        message: SNAPSHOT_MESSAGE.to_string(),
        content: Content::Full(tree),
    }
}

fn existing_commit(git_ref: &str, anchor: &Anchor) -> Planned {
    Planned {
        git_ref: git_ref.to_string(),
        parent: None,
        author: String::new(),
        time: 0,
        message: String::new(),
        content: Content::Existing(anchor.clone()),
    }
}

fn normalized(repo: &NativeRepo, seqs: &ZoneSeqs) -> ZoneSeqs {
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

pub(super) fn plan_main(
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    anchor: Option<&MainAnchor>,
) -> Plan {
    let mut plan = Plan::default();
    let mut seqs = base_seqs(snapshot);
    let mut pending = None;
    if let Some(anchor) = anchor {
        plan.main_tip = Some(plan.push(existing_commit(MAIN_GIT_REF, &anchor.commit)));
        pending = Some(base_tree(repo, snapshot));
    } else if seqs.values().any(|seq| *seq > 0) {
        plan.main_tip = Some(plan.push(snapshot_commit(MAIN_GIT_REF, base_tree(repo, snapshot))));
    }
    plan.states
        .push((seqs.clone(), snapshot.since_repo_seq, plan.main_tip));
    for change in &snapshot.changes {
        let edits = advance(repo, &mut seqs, change);
        if !edits.is_empty() {
            let content = match pending.take() {
                Some(mut tree) => {
                    apply(&mut tree, &edits);
                    Content::Full(tree)
                }
                None => Content::Edits(edits),
            };
            let commit = Planned {
                git_ref: MAIN_GIT_REF.to_string(),
                parent: plan.main_tip,
                author: change.author_id.clone(),
                time: change.occurred_at_unix,
                message: change.message.clone(),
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
    anchor: &MainAnchor,
) -> Plan {
    let mut tree = base_tree(repo, snapshot);
    let mut seqs = base_seqs(snapshot);
    let (mut repo_seq, mut last) = (snapshot.since_repo_seq, None);
    for change in &snapshot.changes {
        apply(&mut tree, &advance(repo, &mut seqs, change));
        (repo_seq, last) = (change.repo_seq, Some(change));
    }
    let mut plan = Plan::default();
    let root = plan.push(existing_commit(MAIN_GIT_REF, &anchor.commit));
    plan.main_tip = Some(root);
    let anchored = normalized(repo, &anchor.seqs);
    plan.states
        .push((anchored.clone(), anchor.repo_seq, plan.main_tip));
    if seqs != anchored {
        let commit = Planned {
            git_ref: MAIN_GIT_REF.to_string(),
            parent: Some(root),
            author: last
                .map_or(SNAPSHOT_AUTHOR, |change| &change.author_id)
                .to_string(),
            time: last.map_or(0, |change| change.occurred_at_unix),
            message: last
                .map_or(SNAPSHOT_MESSAGE, |change| &change.message)
                .to_string(),
            content: Content::Full(tree),
        };
        plan.main_tip = Some(plan.push(commit));
        plan.states.push((seqs, repo_seq, plan.main_tip));
    }
    plan
}

async fn tree_at(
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
    if let Some((zone, seq)) = base
        .iter()
        .find(|(zone, seq)| **seq > 0 && **seq < floor(zone))
    {
        tracing::warn!(
            git_ref,
            %zone,
            seq,
            "skipping a Git request ref whose base history was pruned"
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
    (plan, snapshot, anchors): (&Plan, &NativeExportSnapshot, &Anchors),
    tip: &RequestTip,
) -> Result<Option<PlannedRequest>, ApiError> {
    let git_ref = tip.git_ref.as_str();
    let base = normalized(repo, &tip.revision.base_zone_seqs);
    let parent = plan.base_of(&base);
    let anchor = parent
        .is_none()
        .then(|| anchors.exact.get(&native_state_key(&base)))
        .flatten();
    let bridged = anchor.is_some() || parent.is_some_and(|parent| plan.is_existing(parent));
    let tree = if parent.is_none() || bridged {
        match tree_at(state, repo, snapshot, (git_ref, &base)).await? {
            Some(tree) => Some(tree),
            None => return Ok(None),
        }
    } else {
        None
    };
    let (base, tree) = match (parent, anchor) {
        (Some(parent), _) => (Ok(parent), tree),
        (None, Some(anchor)) => (Err(existing_commit(git_ref, anchor)), tree),
        (None, None) => (
            Err(snapshot_commit(git_ref, tree.unwrap_or_default())),
            None,
        ),
    };
    let edits = visible_edits(repo, &tip.revision.tree_ops());
    let content = match tree {
        Some(mut tree) => {
            apply(&mut tree, &edits);
            Content::Full(tree)
        }
        None => Content::Edits(edits),
    };
    Ok(Some(PlannedRequest {
        git_ref: git_ref.to_string(),
        base,
        tip: Planned {
            git_ref: git_ref.to_string(),
            parent: None,
            author: tip.author_id.clone(),
            time: i64::try_from(tip.revision.created_at_unix).unwrap_or(i64::MAX),
            message: tip.revision.message.clone(),
            content,
        },
        blobs: tip.blobs.clone(),
    }))
}
