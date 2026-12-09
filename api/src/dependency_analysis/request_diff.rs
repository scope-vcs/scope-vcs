use super::{
    analyzer::analyze_snapshot,
    snapshot::{
        self, DeterministicSnapshotError, Snapshot, combined_object_repo, materialize_tree,
        merge_view_request_tree,
    },
};
use crate::{
    error::ApiError,
    git::{cache::GitRepoHandle, request_refs::with_request_revision_store_repo},
    state::AppState,
};
use scope_dependency_analyzer::discover_js_ts_roots;
use scope_domain::{
    dependency_analysis::DependencyAnalysisError,
    dependency_graph::{
        DependencyGraph, DependencyGraphDiff, DependencyRoot, diff_dependency_graphs, sorted_roots,
    },
    repo_config::RepoConfig,
    repository::{RepositoryIncarnation, git::EMPTY_GIT_OID},
    requests::{MainComparisonBase, Request},
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::DependencyGraphCacheKey;
use std::{path::Path, sync::Arc};

mod native;

const TERMINAL_FAILURE: &str = "Dependency diff cannot analyze this request.";
const RETRYABLE_FAILURE: &str = "Dependency diff could not finish. Try again later.";
const UNRECORDED_LANDING: &str = "Dependency diff is unavailable because Scope did not record which main commit this request landed onto.";

pub(crate) enum RequestDependencyDiff {
    Pending,
    Ready(DependencyGraphDiff),
    Failed(&'static str),
}

struct RevisionSnapshots {
    base: Snapshot,
    head: Option<Snapshot>,
}

struct DiffCommits {
    base_oid: String,
    head_oid: String,
}

struct FullMain {
    head_oid: String,
    repo: GitRepoHandle,
}

struct ViewRevision {
    main_ancestor_oid: String,
    base_oid: String,
    head_oid: String,
}

pub(crate) async fn cached_dependency_graph(
    state: &AppState,
    key: Option<&DependencyGraphCacheKey>,
) -> Result<Option<Arc<DependencyGraph>>, ApiError> {
    let Some(key) = key else {
        return Ok(None);
    };
    let repositories = state.metadata.repositories();
    state
        .dependency_graphs
        .load_or_fetch(key, || repositories.load_dependency_graph(key))
        .await
        .map_err(ApiError::from)
}

pub(crate) async fn request_dependency_diff(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    repo_config: &RepoConfig,
    main_graph: Option<&DependencyGraphCacheKey>,
) -> Result<RequestDependencyDiff, ApiError> {
    if state
        .metadata
        .native_vcs()
        .is_native(incarnation.repository_id())
        .await?
    {
        return native::request_dependency_diff(
            state,
            incarnation,
            request,
            repo_config,
            main_graph,
        )
        .await;
    }
    let Some(revision) = state
        .metadata
        .requests()
        .latest_request_revision(&request.id)
        .await?
    else {
        return Ok(RequestDependencyDiff::Pending);
    };
    let main_ancestor_oid = revision.main_ancestor_oid.clone();
    let revision_base_oid = revision.base.review_base_oid().to_owned();
    let head_oid = revision.new_head_oid.clone();
    if head_oid == EMPTY_GIT_OID || head_oid.is_empty() {
        return Ok(RequestDependencyDiff::Pending);
    }
    let full_main = if repo_config.views().is_full(&request.view) {
        None
    } else {
        let landed_onto = match request.main_comparison_base() {
            MainComparisonBase::CurrentMain => None,
            MainComparisonBase::LandedOnto(main_oid) => Some(main_oid.to_owned()),
            MainComparisonBase::Unrecorded => {
                return Ok(RequestDependencyDiff::Failed(UNRECORDED_LANDING));
            }
        };
        let Some(full_main) = full_main(state, incarnation, landed_onto).await? else {
            return Ok(RequestDependencyDiff::Pending);
        };
        Some(full_main)
    };
    let stacked_view = full_main.is_some() && revision_base_oid != main_ancestor_oid;
    let commits = DiffCommits {
        base_oid: match (&full_main, stacked_view) {
            (Some(main), false) => main.head_oid.clone(),
            _ => revision_base_oid.clone(),
        },
        head_oid: head_oid.clone(),
    };
    let cached_base = cached_dependency_graph(
        state,
        main_graph.filter(|key| !stacked_view && key.head_oid == commits.base_oid),
    )
    .await?;
    let scratch = snapshot::scratch_root(state);
    let cancellation = ProcessCancellation::new();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let materialize_cancellation = cancellation.clone();
    let snapshots =
        with_request_revision_store_repo(state, incarnation, request, &revision, move |repo, _| {
            let view = ViewRevision {
                main_ancestor_oid,
                base_oid: revision_base_oid,
                head_oid,
            };
            Ok(match full_main {
                None => materialize_revision(
                    &scratch,
                    repo,
                    &view.base_oid,
                    &view.head_oid,
                    &materialize_cancellation,
                ),
                Some(main) => materialize_view_revision(
                    &scratch,
                    repo,
                    &main,
                    &view,
                    &materialize_cancellation,
                ),
            })
        })
        .await?;
    finish_diff(snapshots, (cached_base, commits), repo_config, cancellation).await
}

async fn finish_diff(
    snapshots: anyhow::Result<RevisionSnapshots>,
    (cached_base, commits): (Option<Arc<DependencyGraph>>, DiffCommits),
    repo_config: &RepoConfig,
    cancellation: ProcessCancellation,
) -> Result<RequestDependencyDiff, ApiError> {
    let config = repo_config.clone();
    let diff = tokio::task::spawn_blocking(move || {
        diff_snapshots(snapshots?, cached_base, &commits, &config, &cancellation)
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(match diff {
        Ok(diff) => RequestDependencyDiff::Ready(diff),
        Err(error) => RequestDependencyDiff::Failed(classify_failure(&error)),
    })
}

struct CancelOnDrop(ProcessCancellation);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn full_main(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    landed_onto: Option<String>,
) -> Result<Option<FullMain>, ApiError> {
    let Some(head) = state
        .metadata
        .repositories()
        .repository_content_source(incarnation)
        .await?
    else {
        return Ok(None);
    };
    let repo = state
        .repository_engine
        .materialize_repository(state, incarnation, &head)
        .await?;
    Ok(Some(FullMain {
        head_oid: landed_onto.unwrap_or(head.head_oid),
        repo,
    }))
}

fn materialize_revision(
    scratch: &Path,
    repo: &Path,
    base_oid: &str,
    head_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<RevisionSnapshots> {
    let base = materialize_tree(scratch, repo, base_oid, cancellation)?;
    let head = (head_oid != base_oid)
        .then(|| materialize_tree(scratch, repo, head_oid, cancellation))
        .transpose()?;
    Ok(RevisionSnapshots { base, head })
}

fn materialize_view_revision(
    scratch: &Path,
    view_repo: &Path,
    main: &FullMain,
    view: &ViewRevision,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<RevisionSnapshots> {
    let objects = combined_object_repo(scratch, &[main.repo.as_ref(), view_repo], cancellation)?;
    let base_tree = if view.base_oid == view.main_ancestor_oid {
        main.head_oid.clone()
    } else {
        merge_view_request_tree(
            &objects.path,
            &view.main_ancestor_oid,
            &main.head_oid,
            &view.base_oid,
            cancellation,
        )?
    };
    let base = materialize_tree(scratch, &objects.path, &base_tree, cancellation)?;
    let head = (view.head_oid != view.base_oid)
        .then(|| {
            let merged = merge_view_request_tree(
                &objects.path,
                &view.main_ancestor_oid,
                &main.head_oid,
                &view.head_oid,
                cancellation,
            )?;
            materialize_tree(scratch, &objects.path, &merged, cancellation)
        })
        .transpose()?;
    Ok(RevisionSnapshots { base, head })
}

fn diff_snapshots(
    snapshots: RevisionSnapshots,
    cached_base: Option<Arc<DependencyGraph>>,
    commits: &DiffCommits,
    config: &RepoConfig,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<DependencyGraphDiff> {
    let head = snapshots
        .head
        .as_ref()
        .map(|snapshot| {
            analyzed_graph(snapshot, &commits.head_oid, cancellation).map(|graph| (snapshot, graph))
        })
        .transpose()?;
    let base_graph = match cached_base.filter(|graph| {
        head.as_ref()
            .is_none_or(|(_, head)| head.extractor_versions == graph.extractor_versions)
    }) {
        Some(graph) => graph,
        None => Arc::new(analyzed_graph(
            &snapshots.base,
            &commits.base_oid,
            cancellation,
        )?),
    };
    let base_roots = graph_roots(&base_graph, &snapshots.base, config);
    let (head_graph, head_roots) = match &head {
        Some((snapshot, graph)) => (graph, graph_roots(graph, snapshot, config)),
        None => (base_graph.as_ref(), base_roots.clone()),
    };
    Ok(diff_dependency_graphs(
        &base_graph,
        head_graph,
        config,
        &base_roots,
        &head_roots,
    )?)
}

fn analyzed_graph(
    snapshot: &Snapshot,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<DependencyGraph> {
    analyze_snapshot(snapshot, commit_oid, cancellation)
}

fn graph_roots(
    graph: &DependencyGraph,
    snapshot: &Snapshot,
    config: &RepoConfig,
) -> Vec<DependencyRoot> {
    sorted_roots(graph.roots.iter().cloned().chain(
        discover_js_ts_roots(&snapshot.source, Some(&snapshot.manifest), Some(config)).roots,
    ))
}

fn classify_failure(error: &anyhow::Error) -> &'static str {
    tracing::warn!(%error, "request dependency diff failed");
    if error.chain().any(|cause| {
        cause.is::<DeterministicSnapshotError>() || cause.is::<DependencyAnalysisError>()
    }) {
        TERMINAL_FAILURE
    } else {
        RETRYABLE_FAILURE
    }
}
