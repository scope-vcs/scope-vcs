use super::access::NativeRepo;
use crate::{
    error::ApiError,
    git::fetch_timing::{self, Phase},
    state::AppState,
};
use blob_packs::{Packs, packed};
use fast_import::{import_blobs, materialize};
use futures_util::StreamExt as _;
use plan::PlannedRequest;
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{GitHubMergeParents, NativeExportSnapshot, NativeRequestRevision};
use scope_vcs::{ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

mod anchored;
mod blob_packs;
mod fast_import;
mod full_history;
mod plan;
mod pushed;
mod release;
mod tip_index;

pub(crate) use anchored::{PushListing, RECENT_COMMITS};
pub(crate) use anchored::{export_anchored, record_anchors};
pub(super) use anchored::{
    export_recorded, list_push_refs, list_refs, narrowed, negotiate_main, only_knows_retired_main,
    refuse_retired_main, wants_only_main,
};
pub(crate) use blob_packs::BlobPacks;
pub(super) use full_history::export_full_history;
pub(super) use pushed::remember_pushed;
pub(crate) use pushed::{PushedTree, pushed_tree};
pub(super) use release::prepare_main;
pub(crate) use tip_index::TipIndex;

const MAX_EXPORT_CHANGES: usize = 256;
pub(crate) const MAIN_GIT_REF: &str = "refs/heads/main";
pub(crate) const REQUEST_GIT_REF_PREFIX: &str = "refs/requests/";
const MAX_EXPORT_BYTES: u64 = 256 * 1024 * 1024;
const SYSTEM_IDENTITY: &str = "Scope <noreply@scopevcs.com>";
const SNAPSHOT_MESSAGE: &str = "Scope snapshot\n";
const BARE_REPO: &str = "repo.git";
const CONCURRENT_REQUEST_LOADS: usize = 8;

pub(crate) type ZoneSeqs = BTreeMap<ZoneId, u64>;
type Tree = BTreeMap<ScopePath, ZoneEntry>;
type Edit = (ScopePath, Option<ZoneEntry>);
pub(crate) type Blobs = BTreeMap<ObjectId, Vec<u8>>;
type InvalidAnchor = (String, String);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MainNegotiation {
    pub(crate) want: String,
    pub(crate) haves: BTreeSet<String>,
}

pub(crate) struct RequestTip {
    git_ref: String,
    author_id: String,
    revision: NativeRequestRevision,
    blobs: Blobs,
    parent: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ExportedTip {
    pub(crate) git_ref: String,
    pub(crate) oid: String,
    pub(crate) revision_id: String,
    pub(crate) base_zone_seqs: ZoneSeqs,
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
        })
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
    repo: PathBuf,
    pub(crate) zone_heads: ZoneSeqs,
    pub(crate) head_repo_seq: u64,
    pub(crate) ref_heads: BTreeMap<String, String>,
    pub(crate) commit_seqs: BTreeMap<String, ZoneSeqs>,
    pub(crate) request_tips: BTreeMap<String, ExportedTip>,
    pub(crate) main_states: Vec<(ZoneSeqs, u64, String)>,
    invalid: Vec<InvalidAnchor>,
    rerooted: bool,
    pub(crate) lacks_older_commits: bool,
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

fn valid_git_ref(git_ref: &str) -> bool {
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

fn reserve(
    request: &PlannedRequest,
    held: &mut BTreeMap<ObjectId, u64>,
) -> Option<BTreeMap<ObjectId, u64>> {
    let mut wanted = request.sizes();
    wanted.retain(|id, _| !held.contains_key(id));
    let extra = request
        .blobs
        .iter()
        .map(|(id, bytes)| (*id, bytes.len() as u64))
        .filter(|(id, _)| !held.contains_key(id));
    let added = wanted
        .iter()
        .map(|(id, size)| (*id, *size))
        .chain(extra)
        .collect::<BTreeMap<_, _>>();
    if total_bytes(held.values()).saturating_add(total_bytes(added.values())) > MAX_EXPORT_BYTES {
        return None;
    }
    held.extend(added);
    Some(wanted)
}

struct Accepted<'a> {
    tip: &'a RequestTip,
    request: PlannedRequest,
    wanted: BTreeMap<ObjectId, u64>,
}

async fn request_packs(
    state: &AppState,
    repo: &NativeRepo,
    accepted: &[Accepted<'_>],
) -> Vec<Result<Arc<Packs>, ApiError>> {
    let loads = accepted
        .iter()
        .map(|accepted| {
            let request_id = Some(accepted.tip.revision.request_id.as_str());
            packed(state, repo, request_id, accepted.wanted.clone())
        })
        .collect::<Vec<_>>();
    futures_util::stream::iter(loads)
        .buffered(CONCURRENT_REQUEST_LOADS)
        .collect()
        .await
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
    for root in &anchors.roots {
        let window = (root.repo_seq, MAX_EXPORT_CHANGES + anchors.chain.len());
        let since = store
            .export_snapshot_since(&repo.repo_id, &repo.zones, window)
            .await?;
        if let Some(snapshot) = since.filter(|snapshot| plan::replayable(snapshot, root)) {
            let plan = plan::plan_main(repo, &snapshot, (Some(root), &anchors.chain));
            return Ok((snapshot, plan));
        }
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
        None => plan::plan_main(repo, &snapshot, (None, &anchors.chain)),
    };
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
    let mut held = plan.sizes();
    if total_bytes(held.values()) > MAX_EXPORT_BYTES {
        return Err(too_large());
    }
    let main = packed(state, &repo, None, held.clone()).await?;
    let mut tips = requests.iter().collect::<Vec<_>>();
    tips.sort_by_cached_key(|tip| (stack_depth(tip, requests), tip.git_ref.clone()));
    let mut refs = BTreeSet::from([MAIN_GIT_REF]);
    let mut parents = BTreeMap::<&str, &RequestTip>::new();
    let mut accepted = Vec::new();
    let mut trees = plan::BaseTrees::default();
    for tip in tips {
        let git_ref = tip.git_ref.as_str();
        if refs.iter().any(|kept| refs_conflict(kept, git_ref)) {
            tracing::warn!(
                git_ref,
                "skipping a Git request ref that collides with another ref"
            );
            continue;
        }
        let parent = tip.parent.as_deref().and_then(|id| parents.get(id));
        let context = (&plan, &snapshot, anchors, &mut trees);
        let Some(request) = plan::plan_request(state, &repo, context, tip, parent.copied()).await?
        else {
            continue;
        };
        let Some(wanted) = reserve(&request, &mut held) else {
            tracing::warn!(
                git_ref,
                "skipping a Git request ref that would exceed the export size limit"
            );
            continue;
        };
        refs.insert(git_ref);
        parents.insert(&tip.revision.request_id, tip);
        accepted.push(Accepted {
            tip,
            request,
            wanted,
        });
    }
    let loaded = request_packs(state, &repo, &accepted).await;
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
                    .is_some_and(|id| parents.contains_key(id) && !planned_tips.contains_key(id));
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
    fetch_timing::phase(Phase::Materialize);
    let (plan, (oids, invalid)) = crate::git::run_blocking(move || {
        let repo = root.join(BARE_REPO);
        crate::git::command::init_bare(&repo, timeout)?;
        let mut blobs = import_blobs(&repo, extra, timeout)?;
        for packs in packs {
            packs.link_into(&repo)?;
            blobs.extend(packs.oids().iter().map(|(id, oid)| (*id, oid.clone())));
        }
        let materialized = materialize(&repo, &plan, &blobs, timeout)?;
        Ok((plan, materialized))
    })
    .await?;
    fetch_timing::phase(Phase::Metadata);
    let mut ref_heads = BTreeMap::new();
    if let Some(main) = plan.main_tip {
        ref_heads.insert(MAIN_GIT_REF.to_string(), oids[main].clone());
    }
    for (git_ref, index) in &plan.request_tips {
        ref_heads.insert(git_ref.clone(), oids[*index].clone());
    }
    let request_tips = planned_tips
        .into_iter()
        .filter_map(|(id, tip)| {
            let exported = ExportedTip {
                git_ref: tip.git_ref.clone(),
                oid: ref_heads.get(&tip.git_ref)?.clone(),
                revision_id: tip.revision.revision_id.clone(),
                base_zone_seqs: tip.revision.base_zone_seqs.clone(),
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
        zone_heads,
        head_repo_seq: plan.states.last().map_or(0, |(_, repo_seq, _)| *repo_seq),
        ref_heads,
        commit_seqs,
        request_tips,
        main_states,
        invalid,
        rerooted: false,
        lacks_older_commits: plan.lacks_older_commits(),
    })
}

#[cfg(test)]
mod tests;
