use super::{
    Anchor, Anchors, Content, ExportedRepo, MAIN_GIT_REF, MAX_EXPORT_BYTES, MAX_LINKED_BYTES, Plan,
    Planned, RequestTip, Tree,
    anchored::anchors_of,
    export,
    plan::{existing_commit, snapshot_commit, squash_main},
    too_large, total_bytes,
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_postgres::db::{
    NativeAnchorScope, NativeAnchorTarget, NativeExportSnapshot, NativeGitAnchors,
};
use scope_vcs::{ObjectId, ZoneEntry};
use std::collections::BTreeSet;

const TOO_FAR_BEHIND: &str = "this clone is too far behind: the changes since it last fetched are too much to send over Git at once. \
     Save your local work, then clone again, or run: git fetch --depth=1000000 <remote>";
pub(super) const TOO_MUCH_AT_ONCE: &str = "these requests and the changes since this clone last fetched are too much to send over Git at once; \
     fetch refs/heads/main first, then one request at a time";
const NEEDS_PROTOCOL_2: &str = "this repository's recent history is too much to send with Git protocol version 0; \
     use Git 2.26 or newer, or run: git -c protocol.version=2 clone";

#[derive(Clone, Copy, Debug)]
pub(crate) enum History<'a> {
    Recent(&'a [String]),
    Since(&'a [String]),
    Listed(&'a BTreeSet<String>),
}

impl<'a> History<'a> {
    pub(super) fn haves(self) -> &'a [String] {
        match self {
            Self::Recent(haves) | Self::Since(haves) => haves,
            Self::Listed(_) => &[],
        }
    }

    pub(super) fn wants(self) -> Option<&'a BTreeSet<String>> {
        match self {
            Self::Listed(wants) => Some(wants),
            Self::Recent(_) | Self::Since(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) enum Reach {
    #[default]
    Recent,
    Since(String),
    Listed,
}

impl Reach {
    fn of(history: History<'_>, found: &NativeGitAnchors) -> Self {
        let held = |haves: &[String]| {
            let newest = found
                .chain
                .iter()
                .find(|main| haves.contains(&main.git_oid));
            newest.map(|main| main.git_oid.clone())
        };
        match history {
            History::Recent(_) => Self::Recent,
            History::Since(haves) => held(haves).map_or(Self::Recent, Self::Since),
            History::Listed(_) => Self::Listed,
        }
    }
}

fn published(commit: &Planned) -> Option<&Anchor> {
    match &commit.content {
        Content::Existing(anchor, _) => Some(anchor),
        Content::Full(_) | Content::Edits(_) => None,
    }
}

pub(super) fn step(tree: &mut Tree, commit: &Planned) -> Vec<ZoneEntry> {
    match commit.content.rebuilt() {
        Content::Full(next) => std::mem::replace(tree, next.clone())
            .into_values()
            .collect(),
        Content::Edits(edits) => edits
            .iter()
            .filter_map(|(path, entry)| match entry {
                Some(entry) => tree.insert(path.clone(), entry.clone()),
                None => tree.remove(path),
            })
            .collect(),
        Content::Existing(..) => Vec::new(),
    }
}

fn bytes_from_each(commits: &[Planned]) -> Vec<u64> {
    let mut tree = Tree::new();
    let replaced = commits
        .iter()
        .map(|commit| step(&mut tree, commit))
        .collect::<Vec<_>>();
    let mut counted = BTreeSet::new();
    let mut add = |entries: Vec<ZoneEntry>| {
        let new = entries
            .into_iter()
            .filter(|entry| counted.insert(entry.object_id))
            .map(|entry| entry.size_bytes);
        new.fold(0, u64::saturating_add)
    };
    let mut total = add(tree.into_values().collect());
    let mut bytes = replaced
        .into_iter()
        .rev()
        .map(|replaced| {
            let from_here = total;
            total = total.saturating_add(add(replaced));
            from_here
        })
        .collect::<Vec<_>>();
    bytes.reverse();
    bytes
}

fn latest_start(plan: &Plan, reach: &Reach) -> usize {
    let commits = &plan.commits;
    let latest = commits
        .iter()
        .rposition(|commit| published(commit).is_some())
        .unwrap_or(commits.len().saturating_sub(1));
    match reach {
        Reach::Recent => latest,
        Reach::Since(held) => commits
            .iter()
            .position(|commit| published(commit).is_some_and(|main| main.oid == *held))
            .unwrap_or(latest),
        Reach::Listed => 0,
    }
}

fn starting_at(mut plan: Plan, start: usize) -> Plan {
    if start == 0 {
        return plan;
    }
    let mut tree = Tree::new();
    for commit in &plan.commits[..=start] {
        step(&mut tree, commit);
    }
    plan.commits[start] = match published(&plan.commits[start]) {
        Some(anchor) => existing_commit(MAIN_GIT_REF, anchor, Some(tree)),
        None => snapshot_commit(MAIN_GIT_REF, tree),
    };
    plan.commits.drain(..start);
    let moved = |index: Option<usize>| index.and_then(|index| index.checked_sub(start));
    for commit in &mut plan.commits {
        commit.parent = moved(commit.parent);
    }
    plan.main_tip = moved(plan.main_tip);
    plan.states.retain_mut(|(.., tip)| {
        *tip = moved(*tip);
        tip.is_some()
    });
    plan.shortened = true;
    plan
}

pub(super) fn fitted(
    repo: &NativeRepo,
    snapshot: &NativeExportSnapshot,
    (plan, anchors): (Plan, &Anchors),
) -> Result<Plan, ApiError> {
    if total_bytes(plan.sizes().values()) <= MAX_EXPORT_BYTES {
        return Ok(plan);
    }
    let bytes = bytes_from_each(&plan.commits);
    if bytes.last().is_none_or(|files| *files > MAX_LINKED_BYTES) {
        return Err(too_large());
    }
    let latest = latest_start(&plan, &anchors.reach);
    let start = bytes[..=latest]
        .iter()
        .position(|bytes| *bytes <= MAX_EXPORT_BYTES)
        .or_else(|| (bytes[latest] <= MAX_LINKED_BYTES).then_some(latest));
    if let Some(start) = start {
        tracing::info!(
            view = %repo.view,
            dropped = start,
            kept = plan.commits.len() - start,
            bytes = bytes[start],
            "sending less Git history than recorded; all of it exceeds the export size limit"
        );
        return Ok(starting_at(plan, start));
    }
    let newest_published = latest_start(&plan, &Reach::Recent);
    match anchors.reach {
        Reach::Since(_) if latest < newest_published => {
            return Err(ApiError::payload_too_large(TOO_FAR_BEHIND));
        }
        Reach::Listed => return Err(ApiError::payload_too_large(NEEDS_PROTOCOL_2)),
        Reach::Recent | Reach::Since(_) => {}
    }
    let Some(anchor) = anchors.roots.last() else {
        return Err(too_large());
    };
    let mut tree = Tree::new();
    for commit in &plan.commits[..=newest_published] {
        step(&mut tree, commit);
    }
    let squashed = squash_main(repo, snapshot, (anchor, Some(tree)));
    if total_bytes(squashed.sizes().values()) > MAX_LINKED_BYTES {
        return Err(too_large());
    }
    Ok(Plan {
        shortened: true,
        ..squashed
    })
}

pub(super) fn making_room(plan: &mut Plan, anchors: &Anchors) -> bool {
    let start = latest_start(plan, &anchors.reach);
    if start == 0 || published(&plan.commits[start]).is_none() {
        return false;
    }
    *plan = starting_at(std::mem::take(plan), start);
    true
}

pub(super) fn batches<'a>(
    missing: impl IntoIterator<Item = (&'a ObjectId, &'a u64)>,
    max_bytes: u64,
) -> Vec<Vec<ObjectId>> {
    let mut batches = Vec::<Vec<ObjectId>>::new();
    let mut filled = max_bytes;
    for (id, size) in missing {
        filled = filled.saturating_add(*size);
        match batches.last_mut() {
            Some(batch) if filled <= max_bytes => batch.push(*id),
            _ => {
                batches.push(vec![*id]);
                filled = *size;
            }
        }
    }
    batches
}

pub(super) async fn export_onto(
    state: &AppState,
    repo: &NativeRepo,
    target: NativeAnchorTarget<'_>,
    (requests, found, history): (&[RequestTip], &NativeGitAnchors, History<'_>),
) -> Result<Option<ExportedRepo>, ApiError> {
    let mut anchors = Anchors {
        reach: Reach::of(history, found),
        ..anchors_of(found)
    };
    let exported = export(state, repo, (requests, &anchors)).await?;
    let main_invalid = exported
        .invalid
        .iter()
        .any(|(git_ref, _)| git_ref == MAIN_GIT_REF);
    if main_invalid && matches!(target.scope, NativeAnchorScope::View(_)) {
        return Ok(None);
    }
    let stale = exported
        .invalid
        .iter()
        .filter(|(git_ref, _)| git_ref != MAIN_GIT_REF)
        .map(|(_, oid)| oid.clone())
        .collect::<BTreeSet<_>>();
    if stale.is_empty() {
        return Ok(Some(exported));
    }
    tracing::warn!(view = %repo.view, "re-exporting request refs whose base anchors went stale");
    drop(exported);
    anchors
        .exact
        .retain(|_, anchor| !stale.contains(&anchor.oid));
    export(state, repo, (requests, &anchors)).await.map(Some)
}
