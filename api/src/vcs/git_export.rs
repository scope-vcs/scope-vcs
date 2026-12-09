use super::{access::NativeRepo, rebuild::ensure_current_policy, storage};
use crate::{error::ApiError, state::AppState};
use fast_import::{FastImport, materialize};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_postgres::db::{NativeExportSnapshot, NativeRequestRevision};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

mod fast_import;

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
type Blobs = BTreeMap<ObjectId, Vec<u8>>;

pub(crate) struct RequestTip {
    git_ref: String,
    author_id: String,
    revision: NativeRequestRevision,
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
        })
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
}

impl ExportedRepo {
    pub(crate) fn main_oid(&self) -> Option<&String> {
        self.ref_heads.get(MAIN_GIT_REF)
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
}

impl Content {
    fn entries(&self) -> Vec<&ZoneEntry> {
        match self {
            Content::Full(tree) => tree.values().collect(),
            Content::Edits(edits) => edits
                .iter()
                .filter_map(|(_, entry)| entry.as_ref())
                .collect(),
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
    states: Vec<(ZoneSeqs, Option<usize>)>,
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
            .find(|(state, _)| state == base)
            .map(|(_, tip)| *tip)
    }

    fn sizes(&self) -> BTreeMap<ObjectId, u64> {
        self.commits
            .iter()
            .flat_map(|commit| commit.content.entries())
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect()
    }
}

struct PlannedRequest {
    git_ref: String,
    base: Result<Option<usize>, Planned>,
    tip: Planned,
}

impl PlannedRequest {
    fn sizes(&self) -> BTreeMap<ObjectId, u64> {
        let snapshot = self.base.as_ref().err().map(|base| base.content.entries());
        snapshot
            .into_iter()
            .flatten()
            .chain(self.tip.content.entries())
            .map(|entry| (entry.object_id, entry.size_bytes))
            .collect()
    }

    fn append_to(self, plan: &mut Plan) {
        let parent = match self.base {
            Ok(parent) => parent,
            Err(snapshot) => Some(plan.push(snapshot)),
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

fn plan_main(repo: &NativeRepo, snapshot: &NativeExportSnapshot) -> Plan {
    let mut plan = Plan::default();
    let mut seqs = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.base_seq))
        .collect::<ZoneSeqs>();
    if seqs.values().any(|seq| *seq > 0) {
        let entries = snapshot
            .zones
            .iter()
            .map(|(zone, export)| (zone, &export.base_entries));
        let tree = visible_tree(repo, entries);
        plan.main_tip = Some(plan.push(snapshot_commit(MAIN_GIT_REF, tree)));
    }
    plan.states.push((seqs.clone(), plan.main_tip));
    for change in &snapshot.changes {
        for zone in &change.zones {
            seqs.insert(zone.zone.clone(), zone.zone_seq);
        }
        let edits = visible_edits(
            repo,
            change.zones.iter().map(|zone| (&zone.zone, &zone.ops)),
        );
        if !edits.is_empty() {
            let commit = Planned {
                git_ref: MAIN_GIT_REF.to_string(),
                parent: plan.main_tip,
                author: change.author_id.clone(),
                time: change.occurred_at_unix,
                message: change.message.clone(),
                content: Content::Edits(edits),
            };
            plan.main_tip = Some(plan.push(commit));
        }
        plan.states.push((seqs.clone(), plan.main_tip));
    }
    plan
}

async fn plan_request(
    state: &AppState,
    repo: &NativeRepo,
    (plan, snapshot): (&Plan, &NativeExportSnapshot),
    tip: &RequestTip,
) -> Result<Option<PlannedRequest>, ApiError> {
    let git_ref = &tip.git_ref;
    let base = repo
        .zones
        .iter()
        .map(|zone| {
            let seq = tip.revision.base_zone_seqs.get(zone).copied();
            (zone.clone(), seq.unwrap_or(0))
        })
        .collect::<ZoneSeqs>();
    let base = match plan.base_of(&base) {
        Some(parent) => Ok(parent),
        None => {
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
                tracing::warn!(git_ref, %zone, seq, "skipping a Git request ref whose base history was pruned");
                return Ok(None);
            }
            let store = state.metadata.native_vcs();
            let mut entries = BTreeMap::new();
            for (zone, seq) in base.iter().filter(|(_, seq)| **seq > 0) {
                let at = store.zone_entries_at(&repo.repo_id, zone, *seq).await?;
                entries.insert(zone.clone(), at);
            }
            Err(snapshot_commit(git_ref, visible_tree(repo, &entries)))
        }
    };
    let tree_ops = tip.revision.tree_ops();
    Ok(Some(PlannedRequest {
        git_ref: git_ref.clone(),
        base,
        tip: Planned {
            git_ref: git_ref.clone(),
            parent: None,
            author: tip.author_id.clone(),
            time: i64::try_from(tip.revision.created_at_unix).unwrap_or(i64::MAX),
            message: tip.revision.message.clone(),
            content: Content::Edits(visible_edits(repo, &tree_ops)),
        },
    }))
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
    let wanted = sizes
        .iter()
        .filter(|(id, _)| !blobs.contains_key(*id))
        .collect::<BTreeMap<_, _>>();
    let loaded_bytes = blobs.values().map(|bytes| bytes.len() as u64).sum::<u64>();
    if loaded_bytes.saturating_add(total_bytes(wanted.values().copied())) > MAX_EXPORT_BYTES {
        return Err("the request would exceed the Git export size limit".to_string());
    }
    let ids = wanted.keys().map(|id| **id).collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(Blobs::new());
    }
    let loaded = storage::load_objects(state, repo, &ids, MAX_EXPORT_BYTES, false)
        .await
        .map_err(|error| error.operator_diagnostic().to_string())?;
    match ids.iter().find(|id| !loaded.contains_key(id)) {
        Some(missing) => Err(format!("native object {missing} is missing from storage")),
        None => Ok(loaded),
    }
}

pub(crate) async fn export_view(
    state: &AppState,
    (repo_id, incarnation_id): (String, String),
    repo_config: RepoConfig,
    view: &ViewId,
    requests: &[RequestTip],
) -> Result<ExportedRepo, ApiError> {
    let repo = NativeRepo::new(repo_id, incarnation_id, repo_config, view);
    ensure_current_policy(state, &repo).await?;
    let snapshot = state
        .metadata
        .native_vcs()
        .export_snapshot(&repo.repo_id, &repo.zones, MAX_EXPORT_CHANGES)
        .await?;
    let zone_heads = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.head.head_seq))
        .collect::<ZoneSeqs>();
    let mut plan = plan_main(&repo, &snapshot);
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
        let Some(request) = plan_request(state, &repo, (&plan, &snapshot), tip).await? else {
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
    let blob_count = blobs.len();
    let dir = tempfile::Builder::new()
        .prefix("scope-native-git-")
        .tempdir_in(state.repository_engine.cache_root())
        .map_err(ApiError::internal)?;
    let root = dir.path().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    let (plan, marks) = crate::git::blocking::run(move || {
        let marks = materialize(&root, FastImport::new(&plan, blobs), timeout)?;
        Ok((plan, marks))
    })
    .await?;
    let oid = |index: usize| {
        marks
            .get(&(blob_count + 1 + index))
            .cloned()
            .ok_or_else(|| ApiError::internal_message("git fast-import lost an exported commit"))
    };
    let mut ref_heads = BTreeMap::new();
    if let Some(main) = plan.main_tip {
        ref_heads.insert(MAIN_GIT_REF.to_string(), oid(main)?);
    }
    for (git_ref, index) in &plan.request_tips {
        ref_heads.insert(git_ref.clone(), oid(*index)?);
    }
    let mut commit_seqs = BTreeMap::new();
    for (seqs, tip) in plan.states {
        if let Some(tip) = tip {
            commit_seqs.insert(oid(tip)?, seqs);
        }
    }
    Ok(ExportedRepo {
        repo: dir.path().join(BARE_REPO),
        _dir: dir,
        zone_heads,
        ref_heads,
        commit_seqs,
    })
}

#[cfg(test)]
mod tests;
