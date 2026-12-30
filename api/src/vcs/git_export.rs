use super::access::NativeRepo;
use crate::{
    error::ApiError,
    git::fetch_timing::{self, Phase},
    runtime_budgets::LongHistory,
    state::AppState,
};
use accepted::{Accepted, CONCURRENT_REQUEST_LOADS, accept_requests, request_packs};
use blob_packs::packed;
use fast_import::{import_blobs, materialize};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{GitHubMergeParents, NativeExportSnapshot, NativeRequestRevision};
use scope_vcs::{ObjectId, ZoneEntry};
use starts::LoneStart;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

mod accepted;
mod anchored;
mod blob_packs;
mod direct;
mod fast_import;
mod folders;
mod full_history;
mod held;
mod listing;
mod plan;
mod pruned;
mod pushed;
mod receive;
mod release;
mod starts;
mod tip_index;
mod turns;
mod unpack;
mod window;

pub(crate) use anchored::{PushListing, RECENT_COMMITS};
pub(crate) use anchored::{export_anchored, record_anchors};
pub(super) use anchored::{
    export_recorded, list_push_refs, main_suffices, narrowed, negotiate_main,
    only_knows_retired_main, refuse_retired_main,
};
pub(crate) use blob_packs::BlobPacks;
pub(crate) use direct::DirectPack;
pub(super) use direct::{main_pack, recent_request, request_pack};
pub(crate) use folders::MainTrees;
pub(super) use full_history::export_full_history;
pub(super) use held::{Held, holds_request};
pub(super) use listing::list_refs;
pub(super) use pruned::{export_for_push, list_for_push};
pub(super) use pushed::remember_pushed;
pub(crate) use pushed::{PushedTree, pushed_tree};
pub(crate) use receive::{ReceivedPush, SentPush};
pub(super) use receive::{receive_direct, through_git};
pub(crate) use release::prepare_first_copy;
pub(super) use release::prepare_main;
pub(crate) use tip_index::TipIndex;
pub(super) use tip_index::forget_unfetchable;
pub(crate) use window::History;

const MAX_EXPORT_CHANGES: usize = 256;
pub(crate) const MAIN_GIT_REF: &str = "refs/heads/main";
pub(crate) const REQUEST_GIT_REF_PREFIX: &str = "refs/requests/";
const MAX_EXPORT_BYTES: u64 = if cfg!(test) { 4 } else { 256 } * 1024 * 1024;
const MAX_LINKED_BYTES: u64 = 2 * MAX_EXPORT_BYTES;
const SNAPSHOT_MESSAGE: &str = "Scope snapshot\n";
const BARE_REPO: &str = "repo.git";

pub(crate) type ZoneSeqs = BTreeMap<ZoneId, u64>;
type Tree = BTreeMap<ScopePath, ZoneEntry>;
type Edit = (ScopePath, Option<ZoneEntry>);
pub(crate) type Blobs = BTreeMap<ObjectId, Vec<u8>>;
type Names = BTreeMap<ObjectId, String>;
type InvalidAnchor = (String, String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MainNegotiation {
    pub(crate) want: String,
    pub(crate) haves: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Shared,
    Alone,
    Asked,
}

pub(crate) struct RequestTip {
    git_ref: String,
    author_id: String,
    revision: NativeRequestRevision,
    blobs: Blobs,
    parent: Option<String>,
    room: Room,
}

#[derive(Clone, Debug)]
pub(crate) struct ExportedTip {
    pub(crate) git_ref: String,
    pub(crate) oid: String,
    pub(crate) revision_id: String,
    pub(crate) base_zone_seqs: ZoneSeqs,
    lone_start: Option<LoneStart>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Anchor {
    pub(crate) oid: String,
    pub(crate) object: String,
}

impl Anchor {
    fn header(&self, name: &str) -> Option<&str> {
        self.object
            .lines()
            .take_while(|line| !line.is_empty())
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
    }

    pub(crate) fn tree(&self) -> Option<&str> {
        self.header("tree")
    }

    pub(crate) fn first_parent(&self) -> Option<&str> {
        self.header("parent")
    }

    pub(crate) fn has_parent(&self) -> bool {
        self.first_parent().is_some()
    }
}

#[derive(Clone)]
pub(crate) struct MainAnchor {
    pub(crate) seqs: ZoneSeqs,
    pub(crate) repo_seq: u64,
    pub(crate) commit: Anchor,
}

type Chain = BTreeMap<String, Anchor>;

#[derive(Default)]
pub(crate) struct Anchors {
    roots: Vec<MainAnchor>,
    chain: Chain,
    exact: Chain,
    reach: window::Reach,
}

impl RequestTip {
    pub(crate) fn new(
        git_ref: String,
        author_id: String,
        revision: NativeRequestRevision,
    ) -> Option<Self> {
        (git_ref != MAIN_GIT_REF && valid_git_ref(&git_ref)).then_some(Self {
            git_ref,
            author_id,
            revision,
            blobs: Blobs::new(),
            parent: None,
            room: Room::Shared,
        })
    }

    pub(crate) fn with_room_alone(self) -> Self {
        let room = Room::Alone;
        Self { room, ..self }
    }

    pub(crate) fn stacked_on(self, parent: Option<String>) -> Self {
        Self { parent, ..self }
    }

    fn created_at(&self) -> i64 {
        i64::try_from(self.revision.created_at_unix).unwrap_or(i64::MAX)
    }

    pub(crate) fn with_blobs(self, blobs: Blobs) -> Self {
        Self { blobs, ..self }
    }

    pub(crate) fn base(&self) -> &ZoneSeqs {
        &self.revision.base_zone_seqs
    }

    pub(crate) fn for_branch(
        branch: &str,
        author_id: String,
        revision: NativeRequestRevision,
    ) -> Option<Self> {
        Self::new(
            format!("{REQUEST_GIT_REF_PREFIX}{branch}"),
            author_id,
            revision,
        )
    }
}

pub(crate) struct ExportedRepo {
    _dir: tempfile::TempDir,
    _long_history: Option<Arc<LongHistory>>,
    repo: PathBuf,
    pub(crate) zone_heads: ZoneSeqs,
    pub(crate) head_repo_seq: u64,
    pub(crate) ref_heads: BTreeMap<String, String>,
    pub(crate) commit_seqs: BTreeMap<String, ZoneSeqs>,
    pub(crate) request_tips: BTreeMap<String, ExportedTip>,
    pruned_tips: BTreeMap<String, String>,
    pub(crate) main_states: Vec<(ZoneSeqs, u64, String)>,
    main_trees: Vec<folders::MainTree>,
    invalid: Vec<InvalidAnchor>,
    rerooted: bool,
    pub(crate) lacks_older_commits: bool,
    pub(crate) shortened: bool,
    crowded: bool,
}

impl ExportedRepo {
    pub(crate) fn attach_merge_parents(
        &mut self,
        parents: &GitHubMergeParents,
        timeout: std::time::Duration,
    ) -> Result<(), ApiError> {
        let oids = self
            .main_states
            .iter()
            .map(|(_, _, oid)| oid.as_str())
            .collect::<Vec<_>>();
        let commits = commit_objects(&self.repo, &oids, timeout)?;
        let last_seqs = self
            .main_states
            .iter()
            .map(|(_, seq, oid)| (oid.clone(), *seq))
            .collect::<BTreeMap<_, _>>();
        let mut rewritten = BTreeMap::new();
        let mut pending = parents.iter().peekable();
        for ((seqs, _, oid), commit) in self.main_states.iter_mut().zip(commits) {
            if let Some(new) = rewritten.get(oid) {
                *oid = String::clone(new);
                continue;
            }
            let Some((tree, body)) = commit.split_once('\n') else {
                return Err(ApiError::internal_message("missing Git tree"));
            };
            let (parent, rest) = match body
                .strip_prefix("parent ")
                .and_then(|s| s.split_once('\n'))
            {
                Some((original, rest)) => (
                    Some(rewritten.get(original).map_or(original, String::as_str)),
                    rest,
                ),
                None => (None, body),
            };
            let mut object = format!("{tree}\n");
            if let Some(ancestor) = parent {
                object.push_str(&format!("parent {ancestor}\n"));
            }
            let through = last_seqs.get(oid).copied().unwrap_or(0);
            while let Some((_, head)) = pending.next_if(|(at, _)| *at <= through) {
                object.push_str(&format!("parent {head}\n"));
            }
            object.push_str(rest);
            let new = fast_import::write_object(&self.repo, "commit", object.as_bytes())?;
            self.commit_seqs.remove(oid);
            self.commit_seqs.insert(new.clone(), seqs.clone());
            rewritten.insert(std::mem::replace(oid, new.clone()), new);
        }
        if let Some(main) = self.ref_heads.get_mut(MAIN_GIT_REF)
            && let Some(new) = rewritten.get(main)
        {
            main.clone_from(new);
        }
        Ok(())
    }

    pub(crate) fn revision_of(&self, request_id: &str) -> Option<&str> {
        let exported = self.request_tips.get(request_id);
        exported
            .map(|tip| &tip.revision_id)
            .or_else(|| self.pruned_tips.get(request_id))
            .map(String::as_str)
    }

    pub(crate) fn main_oid(&self) -> Option<&String> {
        self.ref_heads.get(MAIN_GIT_REF)
    }
}

pub(crate) fn commit_objects(
    repo: &Path,
    oids: &[&str],
    timeout: std::time::Duration,
) -> Result<Vec<String>, ApiError> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let input = oids
        .iter()
        .map(|oid| format!("{oid}\n"))
        .collect::<String>();
    let output = crate::git::command::git_command_output_with_timeout(
        std::process::Command::new("git")
            .arg("--git-dir")
            .arg(repo)
            .args(["cat-file", "--batch"]),
        Some(input.into_bytes()),
        timeout,
    )?;
    fast_import::parse_commit_batch(&output, oids.len())
}

impl AsRef<Path> for ExportedRepo {
    fn as_ref(&self) -> &Path {
        &self.repo
    }
}

pub(super) fn valid_git_ref(git_ref: &str) -> bool {
    git_ref.strip_prefix("refs/").is_some_and(|name| {
        name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && !part.contains("..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
    })
}

fn refs_conflict(left: &str, right: &str) -> bool {
    let nested = |outer: &str, inner: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    left == right || nested(left, right) || nested(right, left)
}

enum Content {
    Full(Tree),
    Edits(Vec<Edit>),
    Existing(Anchor, Option<Box<Content>>),
}

impl Content {
    fn entries(&self) -> Vec<&ZoneEntry> {
        match self.rebuilt() {
            Content::Full(tree) => tree.values().collect(),
            Content::Edits(edits) => edits
                .iter()
                .filter_map(|(_, entry)| entry.as_ref())
                .collect(),
            Content::Existing(..) => Vec::new(),
        }
    }

    fn rebuilt(&self) -> &Content {
        match self {
            Content::Existing(_, Some(content)) => content,
            Content::Full(_) | Content::Edits(_) | Content::Existing(_, None) => self,
        }
    }
}

struct Planned {
    git_ref: String,
    parent: Option<usize>,
    author: String,
    time: i64,
    message: String,
    content: Content,
}

#[derive(Default)]
struct Plan {
    commits: Vec<Planned>,
    main_tip: Option<usize>,
    states: Vec<(ZoneSeqs, u64, Option<usize>)>,
    request_tips: Vec<(String, usize)>,
    shortened: bool,
}

impl Plan {
    fn push(&mut self, commit: Planned) -> usize {
        self.commits.push(commit);
        self.commits.len() - 1
    }

    fn base_of(&self, base: &ZoneSeqs) -> Option<Option<usize>> {
        self.states
            .iter()
            .rev()
            .find(|(state, ..)| state == base)
            .map(|(.., tip)| *tip)
    }

    fn is_existing(&self, index: Option<usize>) -> bool {
        index.is_some_and(|index| matches!(self.commits[index].content, Content::Existing(..)))
    }

    fn rebuilds(&self, index: Option<usize>) -> bool {
        index.is_some_and(|index| {
            matches!(self.commits[index].content, Content::Existing(_, Some(_)))
        })
    }

    fn lacks_older_commits(&self) -> bool {
        let root = self.commits.first().filter(|_| self.main_tip.is_some());
        root.is_some_and(|root| match &root.content {
            Content::Existing(anchor, _) => {
                let snapshot = anchor.object.split_once("\n\n");
                anchor.has_parent()
                    || snapshot.is_some_and(|(_, message)| message == SNAPSHOT_MESSAGE)
            }
            Content::Full(_) | Content::Edits(_) => root.message == SNAPSHOT_MESSAGE,
        })
    }

    fn sizes(&self) -> BTreeMap<ObjectId, u64> {
        self.commits
            .iter()
            .flat_map(|commit| commit.content.entries())
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect()
    }

    fn names(&self) -> Names {
        self.commits
            .iter()
            .flat_map(|commit| commit.content.entries())
            .map(|entry| (entry.object_id, entry.path.as_str().to_string()))
            .collect()
    }
}

fn too_large() -> ApiError {
    ApiError::payload_too_large(format!(
        "this view holds more than {MAX_EXPORT_BYTES} bytes, too much to serve over Git; use scope clone --native"
    ))
}

fn total_bytes<'a>(sizes: impl IntoIterator<Item = &'a u64>) -> u64 {
    sizes
        .into_iter()
        .fold(0_u64, |total, size| total.saturating_add(*size))
}

async fn credit_authors(state: &AppState, plan: &mut Plan) -> Result<(), ApiError> {
    let ids = plan
        .commits
        .iter()
        .map(|commit| commit.author.clone())
        .filter(|author| !author.is_empty())
        .collect::<BTreeSet<_>>();
    let users = state.metadata.auth().users_by_ids(ids).await?;
    for commit in &mut plan.commits {
        commit.author = users
            .get(&commit.author)
            .map(|user| user.handle.clone())
            .unwrap_or_default();
    }
    Ok(())
}

async fn plan_main_of(
    state: &AppState,
    repo: &NativeRepo,
    anchors: &Anchors,
) -> Result<(NativeExportSnapshot, Plan), ApiError> {
    let store = state.metadata.native_vcs();
    if let Some((snapshot, plan)) = plan::replay_published(state, repo, anchors).await? {
        let plan = window::fitted(repo, &snapshot, (plan, anchors))?;
        return Ok((snapshot, plan));
    }
    let snapshot = store
        .export_snapshot(&repo.repo_id, &repo.zones, MAX_EXPORT_CHANGES)
        .await?;
    let plan = match anchors.roots.last() {
        Some(anchor) => {
            let at = (MAIN_GIT_REF, &anchor.seqs);
            let tree = plan::tree_at(state, repo, &snapshot, at).await?;
            plan::squash_main(repo, &snapshot, (anchor, tree))
        }
        None => plan::plan_main(repo, &snapshot),
    };
    let plan = window::fitted(repo, &snapshot, (plan, anchors))?;
    Ok((snapshot, plan))
}

pub(crate) const GIT_EXPORT_DIR: &str = "git-export";

fn repo_dir(state: &AppState) -> Result<tempfile::TempDir, ApiError> {
    private_temp_dir(&state.data_dir.join(GIT_EXPORT_DIR))
}

fn private_temp_dir(root: &Path) -> Result<tempfile::TempDir, ApiError> {
    crate::persistence::ensure_private_dir(root)?;
    tempfile::Builder::new()
        .prefix("scope-native-git-")
        .tempdir_in(root)
        .map_err(ApiError::internal)
}

fn stack_depth(tip: &RequestTip, tips: &[RequestTip]) -> usize {
    let mut depth = 0;
    let mut parent = tip.parent.as_deref();
    while let Some(id) = parent.filter(|_| depth < tips.len()) {
        depth += 1;
        parent = tips
            .iter()
            .find(|tip| tip.revision.request_id == id)
            .and_then(|tip| tip.parent.as_deref());
    }
    depth
}

async fn export(
    state: &AppState,
    repo: &NativeRepo,
    (requests, anchors): (&[RequestTip], &Anchors),
) -> Result<ExportedRepo, ApiError> {
    let repo = repo.clone();
    fetch_timing::path("packed");
    let (snapshot, mut plan) = plan_main_of(state, &repo, anchors).await?;
    let zone_heads = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.head.head_seq))
        .collect::<ZoneSeqs>();
    let mut trees = plan::BaseTrees::default();
    let context = (&plan, &snapshot, anchors, &mut trees);
    let (mut accepted, mut crowded) = accept_requests(state, &repo, context, requests).await?;
    let over_limit = plan.shortened || total_bytes(plan.sizes().values()) > MAX_EXPORT_BYTES;
    if crowded && over_limit && window::making_room(&mut plan, anchors) {
        let context = (&plan, &snapshot, anchors, &mut trees);
        (accepted, crowded) = accept_requests(state, &repo, context, requests).await?;
    }
    let since = over_limit && matches!(anchors.reach, window::Reach::Since(_));
    let asked = requests.iter().any(|tip| tip.room == Room::Asked);
    if crowded && (since || asked) {
        return Err(ApiError::payload_too_large(window::TOO_MUCH_AT_ONCE));
    }
    let sizes = plan.sizes();
    let main_bytes = total_bytes(sizes.values());
    let together = main_bytes.saturating_add(accepted.iter().map(Accepted::bytes).sum());
    let long_history = if main_bytes > MAX_EXPORT_BYTES || (asked && together > MAX_EXPORT_BYTES) {
        let slot = state.runtime_budgets.admit_long_history(&repo.repo_id);
        Some(Arc::new(slot.await?))
    } else {
        None
    };
    let long_main = long_history
        .clone()
        .filter(|_| main_bytes > MAX_EXPORT_BYTES);
    let main = packed(state, &repo, None, (sizes, long_main)).await?;
    let held = main.clone();
    let parents = accepted
        .iter()
        .map(|accepted| accepted.tip.revision.request_id.as_str())
        .collect::<BTreeSet<_>>();
    let at_once = match together {
        0..=MAX_EXPORT_BYTES => CONCURRENT_REQUEST_LOADS,
        _ => 1,
    };
    let loaded = request_packs(state, &repo, (&accepted, at_once)).await;
    fetch_timing::phase(Phase::Metadata);
    let mut available = main.oids().keys().copied().collect::<BTreeSet<_>>();
    let mut packs = vec![main];
    let mut extra = Blobs::new();
    let mut planned_tips = BTreeMap::<&str, &RequestTip>::new();
    for (Accepted { tip, request, .. }, loaded) in accepted.into_iter().zip(loaded) {
        let git_ref = tip.git_ref.as_str();
        match loaded {
            Ok(loaded) => {
                available.extend(loaded.oids().keys());
                packs.push(loaded);
                let orphaned = tip
                    .parent
                    .as_deref()
                    .is_some_and(|id| parents.contains(id) && !planned_tips.contains_key(id));
                if orphaned || request.sizes().keys().any(|id| !available.contains(id)) {
                    tracing::warn!(
                        git_ref,
                        "skipping a Git request ref that needs another skipped request"
                    );
                    continue;
                }
                available.extend(request.blobs.keys());
                extra.extend(request.blobs.clone());
                planned_tips.insert(&tip.revision.request_id, tip);
                request.append_to(&mut plan);
            }
            Err(error) => {
                let reason = error.operator_diagnostic();
                tracing::warn!(git_ref, %reason, "skipping a Git request ref that cannot be exported");
            }
        }
    }
    credit_authors(state, &mut plan).await?;
    let dir = repo_dir(state)?;
    let root = dir.path().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    let latest = anchors.roots.last().map(|main| main.commit.oid.clone());
    fetch_timing::phase(Phase::Materialize);
    let known = state.main_trees.of(&repo);
    let building = state.main_trees.building(&repo);
    let (plan, (oids, invalid), main_trees) = crate::git::run_blocking(move || {
        let repo = root.join(BARE_REPO);
        crate::git::command::init_bare(&repo, timeout)?;
        let mut blobs = import_blobs(&repo, extra, timeout)?;
        for packs in packs {
            packs.link_into(&repo)?;
            blobs.extend(packs.oids().iter().map(|(id, oid)| (*id, oid.clone())));
        }
        let materialized = materialize(&repo, &plan, &blobs, timeout)?;
        let known = known.last().map(|tree| tree.commit_oid.as_str());
        let turn = building.try_lock();
        let main_trees = match latest.as_deref() {
            Some(latest) if known != Some(latest) && turn.is_ok() => {
                folders::published_trees(&plan, &blobs).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        Ok((plan, materialized, main_trees))
    })
    .await?;
    fetch_timing::phase(Phase::Metadata);
    blob_packs::combine_later(state, &repo, held, || plan.names());
    let mut ref_heads = BTreeMap::new();
    if let Some(main) = plan.main_tip {
        ref_heads.insert(MAIN_GIT_REF.to_string(), oids[main].clone());
    }
    for (git_ref, index) in &plan.request_tips {
        ref_heads.insert(git_ref.clone(), oids[*index].clone());
    }
    let mut lone_starts = starts::built(&snapshot, (&plan, &oids));
    let request_tips = planned_tips
        .into_iter()
        .filter_map(|(id, tip)| {
            let exported = ExportedTip {
                git_ref: tip.git_ref.clone(),
                oid: ref_heads.get(&tip.git_ref)?.clone(),
                revision_id: tip.revision.revision_id.clone(),
                base_zone_seqs: tip.revision.base_zone_seqs.clone(),
                lone_start: lone_starts.remove(tip.git_ref.as_str()),
            };
            Some((id.to_string(), exported))
        })
        .collect();
    let mut commit_seqs = BTreeMap::new();
    let mut main_states = Vec::new();
    for (seqs, repo_seq, tip) in &plan.states {
        let Some(tip) = *tip else { continue };
        commit_seqs.insert(oids[tip].clone(), seqs.clone());
        if !plan.is_existing(Some(tip)) {
            main_states.push((seqs.clone(), *repo_seq, oids[tip].clone()));
        }
    }
    Ok(ExportedRepo {
        repo: dir.path().join(BARE_REPO),
        _dir: dir,
        _long_history: long_history,
        zone_heads,
        head_repo_seq: plan.states.last().map_or(0, |(_, repo_seq, _)| *repo_seq),
        ref_heads,
        commit_seqs,
        request_tips,
        pruned_tips: BTreeMap::new(),
        main_states,
        main_trees,
        invalid,
        rerooted: false,
        lacks_older_commits: plan.lacks_older_commits(),
        shortened: plan.shortened,
        crowded,
    })
}

#[cfg(test)]
mod tests;
