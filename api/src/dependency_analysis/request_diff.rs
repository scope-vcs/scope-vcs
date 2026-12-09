use super::{
    analyzer::analyze_snapshot,
    snapshot::{DeterministicSnapshotError, Snapshot},
};
use crate::{error::ApiError, state::AppState};
use scope_dependency_analyzer::discover_js_ts_roots;
use scope_domain::{
    dependency_analysis::DependencyAnalysisError,
    dependency_graph::{
        DependencyGraph, DependencyGraphDiff, DependencyRoot, diff_dependency_graphs, sorted_roots,
    },
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    requests::Request,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::DependencyGraphCacheKey;
use std::sync::Arc;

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
    native::request_dependency_diff(state, incarnation, request, repo_config, main_graph).await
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
