use super::{
    Anchor, Anchors, BARE_REPO, Chain, ExportedRepo, MAIN_GIT_REF, MAX_EXPORT_CHANGES, MainAnchor,
    MainNegotiation, RequestTip, ZoneSeqs, commit_objects, export, fast_import, repo_dir,
};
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

const CHAIN_WINDOW: usize = MAX_EXPORT_CHANGES / 2;
const MAX_CHAIN: usize = 1024;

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

fn chain_of(found: &[NativeGitAnchor]) -> Vec<MainAnchor> {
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

fn anchors_of(found: &NativeGitAnchors) -> Anchors {
    let chain = chain_of(&found.chain);
    let keyed = |anchors: &[MainAnchor]| {
        anchors
            .iter()
            .map(|anchor| (native_state_key(&anchor.seqs), anchor.commit.clone()))
            .collect::<Chain>()
    };
    let exact = found.exact.iter().map(main_anchor).collect::<Vec<_>>();
    let latest = chain.first().filter(|_| chain.len() > 1);
    Anchors {
        roots: chain.last().into_iter().chain(latest).cloned().collect(),
        chain: keyed(&chain),
        exact: keyed(&exact),
    }
}

fn query<'a>(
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
            window: CHAIN_WINDOW,
            cap: MAX_CHAIN,
        },
    }
}

async fn advertised(
    state: &AppState,
    repo: &NativeRepo,
    found: &NativeGitAnchors,
) -> Result<Option<ExportedRepo>, ApiError> {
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
    let dir = repo_dir(state)?;
    let path = dir.path().join(BARE_REPO);
    let anchors = chain.iter().map(|anchor| anchor.commit.clone()).collect();
    let timeout = state.runtime_budgets.git_command_timeout();
    fetch_timing::path("anchors");
    fetch_timing::phase(Phase::Materialize);
    crate::git::run_blocking(move || fast_import::advertise(&path, anchors, timeout)).await?;
    fetch_timing::phase(Phase::Metadata);
    Ok(Some(ExportedRepo {
        repo: dir.path().join(BARE_REPO),
        _dir: dir,
        ref_heads: BTreeMap::from([(MAIN_GIT_REF.to_string(), latest.commit.oid.clone())]),
        commit_seqs: chain
            .iter()
            .rev()
            .map(|anchor| (anchor.commit.oid.clone(), anchor.seqs.clone()))
            .collect(),
        zone_heads: heads,
        request_tips: BTreeMap::new(),
        main_states: Vec::new(),
        invalid: Vec::new(),
        rerooted: false,
    }))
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
    let result = advertised(state, repo, &found).await?;
    if result.is_none() {
        fetch_timing::reason("stale_tip");
    }
    Ok(result)
}

pub(crate) async fn export_anchored(
    state: &AppState,
    target: NativeAnchorTarget<'_>,
    (repo_config, view): (RepoConfig, &ViewId),
    requests: &[RequestTip],
    haves: Option<&[String]>,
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
    let query = query(target.scope, &bases, haves.unwrap_or_default());
    let found = state
        .metadata
        .native_vcs()
        .git_anchors(target, query)
        .await?;
    if haves.is_none()
        && requests.is_empty()
        && let Some(exported) = advertised(state, &repo, &found).await?
    {
        return Ok(exported);
    }
    if haves.is_none() {
        fetch_timing::reason(if requests.is_empty() {
            "ls_refs_no_current_anchor"
        } else {
            "ls_refs_request_tips"
        });
    }
    let mut anchors = anchors_of(&found);
    let exported = export(state, &repo, (requests, &anchors)).await?;
    let main_invalid = exported
        .invalid
        .iter()
        .any(|(git_ref, _)| git_ref == MAIN_GIT_REF);
    if main_invalid && matches!(target.scope, NativeAnchorScope::View(_)) {
        tracing::warn!(
            view = %view,
            "a Git anchor no longer matches native history; exporting the view without anchors"
        );
        let mut exported = export(state, &repo, (requests, &Anchors::default())).await?;
        exported.rerooted = true;
        return Ok(exported);
    }
    let stale = exported
        .invalid
        .iter()
        .filter(|(git_ref, _)| git_ref != MAIN_GIT_REF)
        .map(|(_, oid)| oid.as_str())
        .collect::<BTreeSet<_>>();
    if stale.is_empty() {
        return Ok(exported);
    }
    tracing::warn!(view = %view, "re-exporting request refs whose base anchors went stale");
    anchors
        .exact
        .retain(|_, anchor| !stale.contains(anchor.oid.as_str()));
    export(state, &repo, (requests, &anchors)).await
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
