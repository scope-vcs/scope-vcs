use super::{access::NativeRepo, rebuild::ensure_current_policy, storage};
use crate::{error::ApiError, state::AppState};
use fast_import::materialize;
use plan::PlannedRequest;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_postgres::db::{NativeExportSnapshot, NativeRequestRevision};
use scope_vcs::{ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

mod fast_import;
mod plan;

const MAX_EXPORT_CHANGES: usize = 256;
pub(crate) const MAIN_GIT_REF: &str = "refs/heads/main";
pub(crate) const REQUEST_GIT_REF_PREFIX: &str = "refs/requests/";
const MAX_EXPORT_BYTES: u64 = 256 * 1024 * 1024;
const SNAPSHOT_AUTHOR: &str = "Scope";
const SNAPSHOT_MESSAGE: &str = "Scope snapshot\n";
const BARE_REPO: &str = "repo.git";

pub(crate) type ZoneSeqs = BTreeMap<ZoneId, u64>;
type Tree = BTreeMap<ScopePath, ZoneEntry>;
type Edit = (ScopePath, Option<ZoneEntry>);
pub(crate) type Blobs = BTreeMap<ObjectId, Vec<u8>>;

pub(crate) struct RequestTip {
    git_ref: String,
    author_id: String,
    revision: NativeRequestRevision,
    blobs: Blobs,
}

#[derive(Clone, Debug)]
pub(crate) struct Anchor {
    pub(crate) oid: String,
    pub(crate) object: String,
}

pub(crate) struct MainAnchor {
    pub(crate) seqs: ZoneSeqs,
    pub(crate) repo_seq: u64,
    pub(crate) commit: Anchor,
}

#[derive(Default)]
pub(crate) struct Anchors {
    pub(crate) main: Option<MainAnchor>,
    pub(crate) exact: BTreeMap<String, Anchor>,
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
        })
    }

    pub(crate) fn with_blobs(self, blobs: Blobs) -> Self {
        Self { blobs, ..self }
    }

    pub(crate) fn git_ref(&self) -> &str {
        &self.git_ref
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
    pub(crate) ref_heads: BTreeMap<String, String>,
    pub(crate) commit_seqs: BTreeMap<String, ZoneSeqs>,
    pub(crate) main_states: Vec<(ZoneSeqs, u64, String)>,
}

impl ExportedRepo {
    pub(crate) fn main_oid(&self) -> Option<&String> {
        self.ref_heads.get(MAIN_GIT_REF)
    }

    pub(crate) fn commit_objects(&self, oids: &[&str]) -> Result<Vec<String>, ApiError> {
        if oids.is_empty() {
            return Ok(Vec::new());
        }
        let input = oids
            .iter()
            .map(|oid| format!("{oid}\n"))
            .collect::<String>();
        let output = crate::git::command::git_command_output(
            std::process::Command::new("git")
                .arg("--git-dir")
                .arg(&self.repo)
                .args(["cat-file", "--batch"]),
            Some(input.as_bytes()),
        )?;
        fast_import::parse_commit_batch(&output, oids.len())
    }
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
    Existing(Anchor),
}

impl Content {
    fn entries(&self) -> Vec<&ZoneEntry> {
        match self {
            Content::Full(tree) => tree.values().collect(),
            Content::Edits(edits) => edits
                .iter()
                .filter_map(|(_, entry)| entry.as_ref())
                .collect(),
            Content::Existing(_) => Vec::new(),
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
        index.is_some_and(|index| matches!(self.commits[index].content, Content::Existing(_)))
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

async fn load_main_blobs(
    state: &AppState,
    repo: &NativeRepo,
    plan: &Plan,
) -> Result<Blobs, ApiError> {
    let sizes = plan.sizes();
    if total_bytes(sizes.values()) > MAX_EXPORT_BYTES {
        return Err(too_large());
    }
    let ids = sizes.keys().copied().collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(Blobs::new());
    }
    let blobs = storage::load_objects(state, repo, &ids, MAX_EXPORT_BYTES, true).await?;
    if let Some(missing) = ids.iter().find(|id| !blobs.contains_key(id)) {
        return Err(ApiError::internal_message(format!(
            "native object {missing} is missing from storage"
        )));
    }
    Ok(blobs)
}

async fn load_request_blobs(
    state: &AppState,
    repo: &NativeRepo,
    request: &PlannedRequest,
    blobs: &Blobs,
) -> Result<Blobs, String> {
    let sizes = request.sizes();
    let extra = request.blobs.clone();
    let wanted = sizes
        .iter()
        .filter(|(id, _)| !blobs.contains_key(*id))
        .collect::<BTreeMap<_, _>>();
    let loaded_bytes = blobs
        .values()
        .chain(extra.values())
        .map(|bytes| bytes.len() as u64)
        .sum::<u64>();
    if loaded_bytes.saturating_add(total_bytes(wanted.values().copied())) > MAX_EXPORT_BYTES {
        return Err("the request would exceed the Git export size limit".to_string());
    }
    let ids = wanted.keys().map(|id| **id).collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(extra);
    }
    let mut loaded = storage::load_objects(state, repo, &ids, MAX_EXPORT_BYTES, false)
        .await
        .map_err(|error| error.operator_diagnostic().to_string())?;
    match ids.iter().find(|id| !loaded.contains_key(id)) {
        Some(missing) => Err(format!("native object {missing} is missing from storage")),
        None => {
            loaded.extend(extra);
            Ok(loaded)
        }
    }
}

pub(crate) async fn export_view(
    state: &AppState,
    ids: (String, String),
    repo_config: RepoConfig,
    view: &ViewId,
    requests: &[RequestTip],
) -> Result<ExportedRepo, ApiError> {
    export(
        state,
        ids,
        repo_config,
        view,
        (requests, &Anchors::default()),
    )
    .await
}

async fn plan_main_of(
    state: &AppState,
    repo: &NativeRepo,
    anchor: Option<&MainAnchor>,
) -> Result<(NativeExportSnapshot, Plan), ApiError> {
    let store = state.metadata.native_vcs();
    if let Some(anchor) = anchor {
        let window = (anchor.repo_seq, MAX_EXPORT_CHANGES);
        let since = store
            .export_snapshot_since(&repo.repo_id, &repo.zones, window)
            .await?;
        if let Some(snapshot) = since.filter(|snapshot| plan::replayable(snapshot, anchor)) {
            let plan = plan::plan_main(repo, &snapshot, Some(anchor));
            return Ok((snapshot, plan));
        }
    }
    let snapshot = store
        .export_snapshot(&repo.repo_id, &repo.zones, MAX_EXPORT_CHANGES)
        .await?;
    let plan = match anchor {
        Some(anchor) => plan::squash_main(repo, &snapshot, anchor),
        None => plan::plan_main(repo, &snapshot, None),
    };
    Ok((snapshot, plan))
}

pub(crate) async fn export(
    state: &AppState,
    (repo_id, incarnation_id): (String, String),
    repo_config: RepoConfig,
    view: &ViewId,
    (requests, anchors): (&[RequestTip], &Anchors),
) -> Result<ExportedRepo, ApiError> {
    let repo = NativeRepo::new(repo_id, incarnation_id, repo_config, view);
    ensure_current_policy(state, &repo).await?;
    let (snapshot, mut plan) = plan_main_of(state, &repo, anchors.main.as_ref()).await?;
    let zone_heads = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.head.head_seq))
        .collect::<ZoneSeqs>();
    let mut blobs = load_main_blobs(state, &repo, &plan).await?;
    let mut tips = requests.iter().collect::<Vec<_>>();
    tips.sort_by(|left, right| left.git_ref.cmp(&right.git_ref));
    let mut refs = BTreeSet::from([MAIN_GIT_REF]);
    let mut requests = Vec::new();
    for tip in tips {
        let git_ref = tip.git_ref.as_str();
        if refs.iter().any(|kept| refs_conflict(kept, git_ref)) {
            tracing::warn!(
                git_ref,
                "skipping a Git request ref that collides with another ref"
            );
            continue;
        }
        let planned = (&plan, &snapshot, anchors);
        let Some(request) = plan::plan_request(state, &repo, planned, tip).await? else {
            continue;
        };
        match load_request_blobs(state, &repo, &request, &blobs).await {
            Ok(loaded) => {
                blobs.extend(loaded);
                refs.insert(git_ref);
                requests.push(request);
            }
            Err(reason) => {
                tracing::warn!(git_ref, %reason, "skipping a Git request ref that cannot be exported");
            }
        }
    }
    for request in requests {
        request.append_to(&mut plan);
    }
    let dir = tempfile::Builder::new()
        .prefix("scope-native-git-")
        .tempdir_in(state.repository_engine.cache_root())
        .map_err(ApiError::internal)?;
    let root = dir.path().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    let (plan, oids) = crate::git::blocking::run(move || {
        let oids = materialize(&root, &plan, blobs, timeout)?;
        Ok((plan, oids))
    })
    .await?;
    let mut ref_heads = BTreeMap::new();
    if let Some(main) = plan.main_tip {
        ref_heads.insert(MAIN_GIT_REF.to_string(), oids[main].clone());
    }
    for (git_ref, index) in &plan.request_tips {
        ref_heads.insert(git_ref.clone(), oids[*index].clone());
    }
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
        ref_heads,
        commit_seqs,
        main_states,
    })
}

#[cfg(test)]
mod tests;
