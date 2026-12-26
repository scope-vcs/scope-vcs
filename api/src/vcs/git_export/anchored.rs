use super::{
    Anchor, Anchors, BARE_REPO, Chain, ExportedRepo, MAIN_GIT_REF, MAX_EXPORT_CHANGES, MainAnchor,
    MainNegotiation, RequestTip, ZoneSeqs, commit_objects,
    direct::{Advanced, advanced, remember_requests},
    export, fast_import, refs_conflict, repo_dir, stack_depth,
    tip_index::{self, TipParents},
};
use super::{History, window::export_onto};
use crate::{
    error::ApiError,
    git::fetch_timing::{self, Phase},
    state::AppState,
    vcs::{access::NativeRepo, rebuild::ensure_current_policy},
};
use scope_domain::{repo_config::RepoConfig, views::ViewId};
use scope_postgres::db::{
    NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor, NativeGitAnchors,
    native_state_key,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RECENT_COMMITS: usize = MAX_EXPORT_CHANGES / 2;
const MAX_CHAIN: usize = 1024;
const RETIRED_MAIN: &str = "file visibility changed after this clone last fetched, so the commits between are gone. \
     Save your local work, then clone again, or run: git fetch --depth=1000000 <remote>";
const MAX_PARALLEL_TIP_BUILD: usize = 16;

fn main_anchor(found: &NativeGitAnchor) -> MainAnchor {
    MainAnchor {
        seqs: found.zone_seqs.clone(),
        repo_seq: found.repo_seq,
        commit: Anchor {
            oid: found.git_oid.clone(),
            object: found.commit_object.clone(),
        },
    }
}

pub(super) fn chain_of(found: &[NativeGitAnchor]) -> Vec<MainAnchor> {
    let Some(latest) = found.first().map(main_anchor) else {
        return Vec::new();
    };
    let by_oid = found
        .iter()
        .rev()
        .map(|found| (found.git_oid.as_str(), found))
        .collect::<BTreeMap<_, _>>();
    let mut chain = vec![latest];
    while chain.len() < found.len() {
        let parent = chain.last().and_then(|tip| tip.commit.first_parent());
        match parent.and_then(|parent| by_oid.get(parent)) {
            Some(parent) => chain.push(main_anchor(parent)),
            None => break,
        }
    }
    chain
}

pub(super) fn anchors_of(found: &NativeGitAnchors) -> Anchors {
    let chain = chain_of(&found.chain);
    let keyed = |anchors: &[MainAnchor]| {
        anchors
            .iter()
            .map(|anchor| (native_state_key(&anchor.seqs), anchor.commit.clone()))
            .collect::<Chain>()
    };
    let exact = found.exact.iter().map(main_anchor).collect::<Vec<_>>();
    Anchors {
        chain: keyed(&chain),
        exact: keyed(&exact),
        roots: chain.into_iter().rev().collect(),
        ..Anchors::default()
    }
}

pub(super) async fn current_anchors(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<Anchors, ApiError> {
    let target = repo.git_anchor_target();
    let store = state.metadata.native_vcs();
    let found = store
        .git_anchors(target, query(target.scope, &[], &[]))
        .await?;
    Ok(anchors_of(&found))
}

pub(super) fn query<'a>(
    scope: NativeAnchorScope<'_>,
    bases: &'a [ZoneSeqs],
    haves: &'a [String],
) -> NativeAnchorQuery<'a> {
    match scope {
        NativeAnchorScope::GitHub(_) => NativeAnchorQuery {
            bases,
            ..NativeAnchorQuery::default()
        },
        NativeAnchorScope::View(_) => NativeAnchorQuery {
            bases,
            haves,
            window: RECENT_COMMITS,
            cap: MAX_CHAIN,
        },
    }
}

pub(crate) enum PushListing {
    Current {
        refs: BTreeMap<String, String>,
        shallow: Option<String>,
    },
    Exported(ExportedRepo),
}

struct CurrentRefs {
    chain: Vec<MainAnchor>,
    heads: ZoneSeqs,
    tips: Vec<(String, Anchor)>,
}

enum Listed {
    Current(CurrentRefs),
    Exported(ExportedRepo),
}

async fn current_refs(
    state: &AppState,
    repo: &NativeRepo,
    found: &NativeGitAnchors,
    tips: Vec<(String, Anchor)>,
) -> Result<Option<CurrentRefs>, ApiError> {
    let chain = chain_of(&found.chain);
    let Some(latest) = chain.first() else {
        return Ok(None);
    };
    let heads = state
        .metadata
        .native_vcs()
        .zone_heads(&repo.repo_id, &repo.zones)
        .await?
        .into_iter()
        .map(|(zone, head)| (zone, head.head_seq))
        .collect::<ZoneSeqs>();
    if native_state_key(&heads) != native_state_key(&latest.seqs) {
        return Ok(None);
    }
    Ok(Some(CurrentRefs { chain, heads, tips }))
}

impl CurrentRefs {
    fn listing(self) -> PushListing {
        fetch_timing::path("listing");
        let main = self.chain.first().map(|main| main.commit.oid.clone());
        let root = self.chain.last().filter(|root| root.commit.has_parent());
        PushListing::Current {
            shallow: root.map(|root| root.commit.oid.clone()),
            refs: main
                .map(|oid| (MAIN_GIT_REF.to_string(), oid))
                .into_iter()
                .chain(
                    self.tips
                        .into_iter()
                        .map(|(git_ref, tip)| (git_ref, tip.oid)),
                )
                .collect(),
        }
    }
}

async fn advertised(state: &AppState, current: CurrentRefs) -> Result<ExportedRepo, ApiError> {
    let CurrentRefs { chain, heads, tips } = current;
    let ref_heads = chain
        .first()
        .map(|latest| (MAIN_GIT_REF.to_string(), latest.commit.oid.clone()))
        .into_iter()
        .collect();
    let dir = repo_dir(state)?;
    let path = dir.path().join(BARE_REPO);
    let anchors = chain.iter().map(|anchor| anchor.commit.clone()).collect();
    let timeout = state.runtime_budgets.git_command_timeout();
    fetch_timing::path("anchors");
    fetch_timing::phase(Phase::Materialize);
    crate::git::run_blocking(move || fast_import::advertise(&path, anchors, tips, timeout)).await?;
    fetch_timing::phase(Phase::Metadata);
    Ok(ExportedRepo {
        repo: dir.path().join(BARE_REPO),
        _dir: dir,
        _long_history: None,
        ref_heads,
        commit_seqs: chain
            .iter()
            .rev()
            .map(|anchor| (anchor.commit.oid.clone(), anchor.seqs.clone()))
            .collect(),
        zone_heads: heads,
        head_repo_seq: chain.first().map_or(0, |latest| latest.repo_seq),
        request_tips: BTreeMap::new(),
        main_states: Vec::new(),
        main_trees: Vec::new(),
        invalid: Vec::new(),
        rerooted: false,
        lacks_older_commits: false,
        shortened: false,
    })
}

impl NativeRepo {
    pub(in crate::vcs) fn git_anchor_target(&self) -> NativeAnchorTarget<'_> {
        NativeAnchorTarget {
            repo_id: &self.repo_id,
            incarnation_id: &self.incarnation_id,
            scope: NativeAnchorScope::View(self.view.as_str()),
        }
    }
}

async fn view_anchors(
    state: &AppState,
    repo: &NativeRepo,
    bases: &[ZoneSeqs],
    haves: &[String],
) -> Result<NativeGitAnchors, ApiError> {
    ensure_current_policy(state, repo).await?;
    let target = repo.git_anchor_target();
    Ok(state
        .metadata
        .native_vcs()
        .git_anchors(target, query(target.scope, bases, haves))
        .await?)
}

struct Known {
    found: NativeGitAnchors,
    handles: BTreeMap<String, String>,
    base_oids: BTreeMap<String, String>,
    commits: BTreeMap<String, Anchor>,
}

async fn known_tips(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    haves: &[String],
) -> Result<Known, ApiError> {
    let bases = tips
        .iter()
        .map(|tip| tip.base().clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let found = view_anchors(state, repo, &bases, haves).await?;
    let authors = tips
        .iter()
        .map(|tip| tip.author_id.clone())
        .filter(|author| !author.is_empty())
        .collect::<BTreeSet<_>>();
    let handles = state
        .metadata
        .auth()
        .users_by_ids(authors)
        .await?
        .into_iter()
        .map(|(id, user)| (id, user.handle))
        .collect();
    let base_oids = found
        .exact
        .iter()
        .map(|anchor| (native_state_key(&anchor.zone_seqs), anchor.git_oid.clone()))
        .collect();
    let mut known = Known {
        found,
        handles,
        base_oids,
        commits: BTreeMap::new(),
    };
    known.commits = tip_index::resolve(state, &known.parents(repo), tips).await?;
    Ok(known)
}

impl Known {
    fn missing(&self, tips: &[RequestTip]) -> BTreeSet<String> {
        tips.iter()
            .map(|tip| tip.revision.request_id.clone())
            .filter(|id| !self.commits.contains_key(id))
            .collect()
    }

    fn parents<'a>(&'a self, repo: &'a NativeRepo) -> TipParents<'a> {
        TipParents {
            repo,
            handles: &self.handles,
            base_oids: &self.base_oids,
        }
    }
}

fn with_ancestors(tips: &[RequestTip], mut chosen: BTreeSet<String>) -> BTreeSet<String> {
    let mut pending = chosen.iter().cloned().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        let tip = tips.iter().find(|tip| tip.revision.request_id == id);
        if let Some(parent) = tip.and_then(|tip| tip.parent.clone())
            && chosen.insert(parent.clone())
        {
            pending.push(parent);
        }
    }
    chosen
}

fn listing(tips: &[RequestTip], known: &BTreeMap<String, Anchor>) -> Vec<(String, Anchor)> {
    let mut ordered = tips.iter().collect::<Vec<_>>();
    ordered.sort_by_cached_key(|tip| (stack_depth(tip, tips), tip.git_ref.clone()));
    let mut listed = Vec::<(String, Anchor)>::new();
    for tip in ordered {
        let conflicts = refs_conflict(MAIN_GIT_REF, &tip.git_ref)
            || listed
                .iter()
                .any(|(kept, _)| refs_conflict(kept, &tip.git_ref));
        if let Some(commit) = known.get(&tip.revision.request_id)
            && !conflicts
        {
            listed.push((tip.git_ref.clone(), commit.clone()));
        }
    }
    listed
}

async fn remember_tips(
    state: &AppState,
    (repo, known): (&NativeRepo, &Known),
    tips: &[RequestTip],
    exported: &ExportedRepo,
) -> Result<(), ApiError> {
    let built = tips
        .iter()
        .filter_map(|tip| {
            let exported = exported.request_tips.get(&tip.revision.request_id)?;
            Some((tip, exported.oid.clone()))
        })
        .collect::<Vec<_>>();
    let oids = built.iter().map(|(_, oid)| oid.clone()).collect::<Vec<_>>();
    let path = exported.repo.clone();
    let timeout = state.runtime_budgets.git_command_timeout();
    let objects = crate::git::run_blocking(move || {
        let oids = oids.iter().map(String::as_str).collect::<Vec<_>>();
        commit_objects(&path, &oids, timeout)
    })
    .await?;
    let commits = built
        .into_iter()
        .zip(objects)
        .map(|((tip, oid), object)| (tip, Anchor { oid, object }))
        .collect();
    tip_index::remember(state, &known.parents(repo), commits).await;
    Ok(())
}

pub(in crate::vcs) async fn list_refs(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
) -> Result<ExportedRepo, ApiError> {
    match listed(state, repo, tips).await? {
        Listed::Current(current) => advertised(state, current).await,
        Listed::Exported(exported) => Ok(exported),
    }
}

pub(in crate::vcs) async fn list_push_refs(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
) -> Result<PushListing, ApiError> {
    Ok(match listed(state, repo, tips).await? {
        Listed::Current(current) => current.listing(),
        Listed::Exported(exported) => PushListing::Exported(exported),
    })
}

async fn listed(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
) -> Result<Listed, ApiError> {
    let mut known = known_tips(state, repo, &tips, &[]).await?;
    let lock = state.request_tips.building(repo);
    let mut building = None;
    if known.missing(&tips).len() > MAX_PARALLEL_TIP_BUILD {
        building = Some(lock.lock().await);
        known.commits = tip_index::resolve(state, &known.parents(repo), &tips).await?;
    }
    let mut unknown = known.missing(&tips);
    if (1..=MAX_PARALLEL_TIP_BUILD).contains(&unknown.len()) {
        let missing = tips
            .iter()
            .filter(|tip| unknown.contains(&tip.revision.request_id));
        remember_requests(state, &known.parents(repo), missing).await;
        known.commits = tip_index::resolve(state, &known.parents(repo), &tips).await?;
        unknown = known.missing(&tips);
    }
    if unknown.is_empty() {
        drop(building.take());
        let listed = listing(&tips, &known.commits);
        if let Some(current) = current_refs(state, repo, &known.found, listed.clone()).await? {
            return Ok(Listed::Current(current));
        }
        if let Some(Advanced { chain, heads }) = advanced(state, repo, &known.found).await {
            let tips = listed;
            return Ok(Listed::Current(CurrentRefs { chain, heads, tips }));
        }
    }
    fetch_timing::reason(if unknown.is_empty() {
        "ls_refs_no_current_anchor"
    } else {
        "ls_refs_request_tips"
    });
    let needed = with_ancestors(&tips, unknown);
    let (built, rest) = tips
        .into_iter()
        .partition::<Vec<_>, _>(|tip| needed.contains(&tip.revision.request_id));
    let exported = export_recorded(state, repo, &built, History::Recent(&[])).await?;
    remember_tips(state, (repo, &known), &built, &exported).await?;
    drop(building);
    if rest.is_empty() {
        return Ok(Listed::Exported(exported));
    }
    let exportable = exported
        .request_tips
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    drop(exported);
    let tips = built.into_iter().chain(rest).collect::<Vec<_>>();
    let known = known_tips(state, repo, &tips, &[]).await?;
    let unanchored = known
        .missing(&tips)
        .iter()
        .any(|id| exportable.contains(id));
    if !unanchored {
        let listed = listing(&tips, &known.commits);
        if let Some(current) = current_refs(state, repo, &known.found, listed).await? {
            return Ok(Listed::Current(current));
        }
    }
    Ok(Listed::Exported(
        export_recorded(state, repo, &tips, History::Recent(&[])).await?,
    ))
}

pub(in crate::vcs) async fn export_recorded(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    history: History<'_>,
) -> Result<ExportedRepo, ApiError> {
    let target = repo.git_anchor_target();
    let config = || (repo.repo_config.clone(), &repo.view);
    let mut exported = export_anchored(state, target, config(), tips, history).await?;
    if !record_anchors(state, target, &exported).await? {
        state.main_trees.remember(repo, &mut exported);
        return Ok(exported);
    }
    tracing::info!(view = %repo.view, "another export anchored this state first; re-exporting");
    drop(exported);
    let exported = export_anchored(state, target, config(), tips, history).await?;
    record_anchors(state, target, &exported).await?;
    Ok(exported)
}

pub(in crate::vcs) async fn wants_only_main(
    state: &AppState,
    repo: &NativeRepo,
    wants: &BTreeSet<String>,
    haves: &[String],
) -> Result<bool, ApiError> {
    if wants.is_empty() {
        return Ok(false);
    }
    let found = view_anchors(state, repo, &[], haves).await?;
    let main = chain_of(&found.chain)
        .into_iter()
        .map(|anchor| anchor.commit.oid)
        .collect::<BTreeSet<_>>();
    Ok(wants.is_subset(&main))
}

pub(in crate::vcs) async fn narrowed(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
    (wants, haves): (&BTreeSet<String>, &[String]),
) -> Result<Vec<RequestTip>, ApiError> {
    let known = known_tips(state, repo, &tips, haves).await?;
    let mut missing = wants.clone();
    for anchor in chain_of(&known.found.chain) {
        missing.remove(&anchor.commit.oid);
    }
    let mut chosen = known
        .commits
        .iter()
        .filter(|(_, commit)| missing.remove(&commit.oid))
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    if wants.is_empty() {
        return Ok(tips);
    }
    let mut tips = tips;
    for oid in missing {
        let Some(id) = restore_listed(state, (repo, &known), &mut tips, &oid).await? else {
            return Ok(tips);
        };
        chosen.insert(id);
    }
    let chosen = with_ancestors(&tips, chosen);
    Ok(tips
        .into_iter()
        .filter(|tip| chosen.contains(&tip.revision.request_id))
        .collect())
}

async fn restore_listed(
    state: &AppState,
    (repo, known): (&NativeRepo, &Known),
    tips: &mut [RequestTip],
    oid: &str,
) -> Result<Option<String>, ApiError> {
    let Some(listed) = tip_index::listed(state, repo, oid).await? else {
        return Ok(None);
    };
    let Some(tip) = tips
        .iter_mut()
        .find(|tip| tip.revision.request_id == listed.request_id)
    else {
        return Ok(None);
    };
    let revision = state
        .metadata
        .native_vcs()
        .request_revision(&listed.request_id, &listed.revision_id)
        .await?
        .filter(|revision| revision.authorized(&repo.repo_config, &repo.view));
    let Some(revision) = revision else {
        return Ok(None);
    };
    let current_parent = tip.parent.as_ref().and_then(|id| known.commits.get(id));
    if current_parent.is_none_or(|parent| parent.oid != listed.parent_oid) {
        tip.parent = None;
    }
    tip.revision = revision;
    Ok(Some(listed.request_id))
}

pub(in crate::vcs) async fn only_knows_retired_main(
    state: &AppState,
    repo: &NativeRepo,
    fetched: &[String],
    held: &[String],
) -> Result<bool, ApiError> {
    if fetched.is_empty() {
        return Ok(false);
    }
    ensure_current_policy(state, repo).await?;
    let store = state.metadata.native_vcs();
    Ok(store
        .only_knows_retired_main(repo.git_anchor_target(), fetched, held)
        .await?)
}

pub(in crate::vcs) async fn refuse_retired_main(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    held: &[String],
) -> Result<(), ApiError> {
    let known = known_tips(state, repo, tips, &[]).await?;
    let holds_request = known
        .commits
        .values()
        .any(|commit| held.contains(&commit.oid));
    if holds_request {
        return Ok(());
    }
    Err(ApiError::conflict(RETIRED_MAIN))
}

pub(in crate::vcs) async fn negotiate_main(
    state: &AppState,
    repo: &NativeRepo,
    round: &MainNegotiation,
    anchor_hints: &[String],
) -> Result<Option<ExportedRepo>, ApiError> {
    fetch_timing::phase(Phase::Negotiation);
    ensure_current_policy(state, repo).await?;
    let target = repo.git_anchor_target();
    let found = state
        .metadata
        .native_vcs()
        .git_anchors(target, query(target.scope, &[], anchor_hints))
        .await?;
    let wants_main = found
        .chain
        .first()
        .is_some_and(|tip| tip.git_oid == round.want);
    let has_common_commit = found
        .chain
        .iter()
        .any(|anchor| round.haves.contains(&anchor.git_oid));
    if !wants_main || has_common_commit {
        fetch_timing::reason(if !wants_main {
            "unmatched_tip"
        } else {
            "common_commit"
        });
        return Ok(None);
    }
    fetch_timing::reason("no_common_commit");
    match current_refs(state, repo, &found, Vec::new()).await? {
        Some(current) => advertised(state, current).await.map(Some),
        None => {
            fetch_timing::reason("stale_tip");
            Ok(None)
        }
    }
}

pub(crate) async fn export_anchored(
    state: &AppState,
    target: NativeAnchorTarget<'_>,
    (repo_config, view): (RepoConfig, &ViewId),
    requests: &[RequestTip],
    history: History<'_>,
) -> Result<ExportedRepo, ApiError> {
    let repo = NativeRepo::new(
        target.repo_id.to_string(),
        target.incarnation_id.to_string(),
        repo_config,
        view,
    );
    ensure_current_policy(state, &repo).await?;
    let bases = requests
        .iter()
        .map(|tip| tip.base().clone())
        .collect::<Vec<_>>();
    let query = query(target.scope, &bases, history.haves());
    let found = state
        .metadata
        .native_vcs()
        .git_anchors(target, query)
        .await?;
    if let Some(exported) = export_onto(state, &repo, target, (requests, &found, history)).await? {
        return Ok(exported);
    }
    tracing::warn!(
        view = %view,
        "a Git anchor no longer matches native history; exporting the view without anchors"
    );
    let mut exported = export(state, &repo, (requests, &Anchors::default())).await?;
    exported.rerooted = true;
    Ok(exported)
}

pub(crate) async fn record_anchors(
    state: &AppState,
    target: NativeAnchorTarget<'_>,
    exported: &ExportedRepo,
) -> Result<bool, ApiError> {
    let (repo, states) = (exported.repo.clone(), exported.main_states.clone());
    if states.is_empty() && !exported.rerooted {
        return Ok(false);
    }
    let timeout = state.runtime_budgets.git_command_timeout();
    let anchors = crate::git::run_blocking(move || {
        let oids = states
            .iter()
            .map(|(.., oid)| oid.as_str())
            .collect::<Vec<_>>();
        let objects = commit_objects(&repo, &oids, timeout)?;
        Ok(states
            .into_iter()
            .zip(objects)
            .map(
                |((zone_seqs, repo_seq, git_oid), commit_object)| NativeGitAnchor {
                    zone_seqs,
                    repo_seq,
                    git_oid,
                    commit_object,
                },
            )
            .collect::<Vec<_>>())
    })
    .await?;
    let store = state.metadata.native_vcs();
    Ok(store
        .record_git_anchors(target, &anchors, exported.rerooted)
        .await?)
}
