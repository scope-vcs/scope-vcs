use super::{
    analyzer::active_extractor_versions,
    cache::DiffLookup,
    reading::Reading,
    snapshot::{self, DeterministicSnapshotError, NativeSource, Snapshot, SnapshotInputs},
};
use crate::{
    background_work::StopSignal, error::ApiError, persistence::unix_now, state::AppState,
    vcs::merge_dependency_request,
};
use scope_dependency_analyzer::discover_js_ts_roots;
use scope_domain::{
    dependency_analysis::{DependencyAnalysisError, ExtractorVersions, POLYGLOT_FAILURE_GAP},
    dependency_graph::{
        DependencyGraph, DependencyGraphDiff, DependencyRoot, diff_dependency_graphs, sorted_roots,
    },
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    requests::{MainComparisonBase, Request, RequestBase},
    views::ZoneId,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::{
    DependencyGraphCacheKey, NativeRequestRevision, NativeZoneOps, NativeZoneSeqs,
    StoredRequestDependencyDiff, native_snapshot_files,
};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry, native_empty_main_oid};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::OwnedMutexGuard;

const DIFF_VERSION: &str = "request-diff-1";
const EARLY_DIFF_AGE_SECONDS: u64 = 7 * 24 * 60 * 60;

const TERMINAL_FAILURE: &str = "Dependency diff cannot analyze this request.";
const RETRYABLE_FAILURE: &str = "Dependency diff could not finish. Try again later.";
const INCOMPLETE_CHECK: &str =
    "The import check did not finish. Broken imports may be missing or wrongly listed as new.";
const UNRECORDED_LANDING: &str = "Dependency diff is unavailable because Scope did not record which main commit this request landed onto.";

pub(crate) enum RequestDependencyDiff {
    Pending,
    Ready(DependencyGraphDiff),
    Incomplete(DependencyGraphDiff, &'static str),
    Unavailable(&'static str),
    Failed(&'static str),
}

struct DiffInputs {
    versions: ExtractorVersions,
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
    if let Some(graph) = state.dependency_cache.graph(key) {
        return Ok(Some(graph));
    }
    let graph = state
        .metadata
        .repositories()
        .load_dependency_graph(key)
        .await?
        .map(Arc::new);
    if let Some(graph) = &graph {
        state.dependency_cache.insert_graph(key, graph);
    }
    Ok(graph)
}

struct CancelOnDrop(ProcessCancellation);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct AnalyzedSnapshot {
    snapshot: Snapshot,
    graph: Arc<DependencyGraph>,
}

fn diff_snapshots(
    base: &AnalyzedSnapshot,
    head: Option<&AnalyzedSnapshot>,
    versions: &ExtractorVersions,
    config: &RepoConfig,
) -> anyhow::Result<(DependencyGraphDiff, bool)> {
    let base_roots = graph_roots(&base.graph, &base.snapshot, config);
    let head_roots = match head {
        Some(head) => graph_roots(&head.graph, &head.snapshot, config),
        None => base_roots.clone(),
    };
    let head_graph = &head.unwrap_or(base).graph;
    let complete = [&base.graph, head_graph].into_iter().all(|graph| {
        graph.extractor_versions == *versions
            && !graph
                .gaps
                .iter()
                .any(|gap| gap.reason == POLYGLOT_FAILURE_GAP)
    });
    let diff = diff_dependency_graphs(&base.graph, head_graph, config, &base_roots, &head_roots)?;
    Ok((diff, complete))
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

const PRUNED_HISTORY: &str = "Dependency diff is unavailable because Scope pruned the main history this request compares against.";

type Tree = BTreeMap<ScopePath, (ZoneId, ZoneEntry)>;
type Blobs = BTreeMap<ObjectId, Vec<u8>>;

struct Target<'a> {
    state: &'a AppState,
    incarnation: &'a RepositoryIncarnation,
    config: &'a RepoConfig,
    revision: &'a NativeRequestRevision,
    seqs: &'a NativeZoneSeqs,
    main: &'a Tree,
}

pub(crate) async fn request_dependency_diff(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    repo_config: &RepoConfig,
    main_graph: Option<&DependencyGraphCacheKey>,
) -> Result<RequestDependencyDiff, ApiError> {
    let store = state.metadata.native_vcs();
    let repo_id = incarnation.repository_id();
    let Some(recorded) = state
        .metadata
        .requests()
        .latest_request_revision(&request.id)
        .await?
    else {
        return Ok(RequestDependencyDiff::Pending);
    };
    let Some(revision) = store.request_revision(&request.id, &recorded.id).await? else {
        return Ok(RequestDependencyDiff::Pending);
    };
    let current = store.main_state(repo_id).await?;
    let views = repo_config.views();
    let full = views.is_full(&request.view);
    let (seqs, main_oid) = if full {
        let nonzero = |(_, seq): &(&ZoneId, &u64)| **seq > 0;
        let main_oid = current
            .filter(|main| {
                let base = revision.base_zone_seqs.iter().filter(nonzero);
                main.zone_seqs.iter().filter(nonzero).eq(base)
            })
            .map(|main| main.main_oid);
        (revision.base_zone_seqs.clone(), main_oid)
    } else {
        match request.main_comparison_base() {
            MainComparisonBase::CurrentMain => match current {
                Some(main) => (main.zone_seqs, Some(main.main_oid)),
                None => return Ok(RequestDependencyDiff::Pending),
            },
            MainComparisonBase::LandedOnto(oid)
                if oid == native_empty_main_oid(incarnation.incarnation_id()) =>
            {
                (NativeZoneSeqs::new(), Some(oid.to_owned()))
            }
            MainComparisonBase::LandedOnto(oid) => {
                let Some(repo_seq) = store.main_state_seq(repo_id, oid).await? else {
                    return Ok(RequestDependencyDiff::Unavailable(UNRECORDED_LANDING));
                };
                let zones = views
                    .view_zones(views.full())
                    .into_iter()
                    .collect::<Vec<_>>();
                let seqs = store.zone_seqs_at(repo_id, &zones, repo_seq).await?;
                (seqs, Some(oid.to_owned()))
            }
            MainComparisonBase::Unrecorded => {
                return Ok(RequestDependencyDiff::Unavailable(UNRECORDED_LANDING));
            }
        }
    };
    let versions = active_extractor_versions();
    let request_base = &request.change()?.base;
    let main_oid_if_diff_follows_main = main_oid.as_ref().filter(|_| !full);
    let key: [u8; 32] = Sha256::digest(
        serde_json::to_vec(&(
            incarnation,
            &request.id,
            &request.view,
            request_base,
            &recorded.id,
            &recorded.base,
            &revision.head_oid,
            &main_oid_if_diff_follows_main,
            &seqs,
            repo_config,
            &versions,
        ))
        .map_err(ApiError::internal)?,
    )
    .into();
    let cache = &state.dependency_cache;
    let lookup = cache.lookup_diff(key).await;
    let floors = store.all_zone_heads(repo_id, &[]).await?;
    let pruned = |zone: &ZoneId, seqs: &NativeZoneSeqs| {
        floors.get(zone).is_some_and(|head| {
            head.history_floor_seq > 0
                && seqs.get(zone).copied().unwrap_or(0) <= head.history_floor_seq
        })
    };
    let mut touched = revision.zone_ops.keys().chain(revision.base_ops.keys());
    if floors.keys().any(|zone| pruned(zone, &seqs))
        || touched.any(|zone| pruned(zone, &revision.base_zone_seqs))
    {
        return Ok(RequestDependencyDiff::Unavailable(PRUNED_HISTORY));
    }
    let guard = match lookup {
        DiffLookup::Hit(diff) => return Ok(RequestDependencyDiff::Ready((*diff).clone())),
        DiffLookup::Busy => return Ok(RequestDependencyDiff::Failed(RETRYABLE_FAILURE)),
        DiffLookup::Compute(guard) => guard,
    };
    let stored_key = hex::encode(key);
    let jobs = state.metadata.jobs();
    match jobs
        .load_request_dependency_diff(incarnation, &request.id, &stored_key)
        .await
    {
        Ok(Some(diff)) => {
            cache.insert_diff(key, &diff);
            return Ok(RequestDependencyDiff::Ready(diff));
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "stored request dependency diff could not be read"),
    }
    let mut main = Tree::new();
    for (zone, seq) in seqs.iter().filter(|(_, seq)| **seq > 0) {
        for entry in store.zone_entries_at(repo_id, zone, *seq).await? {
            main.insert(entry.path.clone(), (zone.clone(), entry));
        }
    }
    let target = Target {
        state,
        incarnation,
        config: repo_config,
        revision: &revision,
        seqs: &seqs,
        main: &main,
    };
    let (stacked, trees, merged) = if full {
        let base = apply(main.clone(), &revision.base_ops);
        let head = apply(base.clone(), &revision.zone_ops);
        let stacked = !revision.base_ops.is_empty();
        (stacked, (base, head), Blobs::new())
    } else {
        let merged = match request_base {
            RequestBase::Main { .. } => target
                .merge(&revision.zone_ops, Some(&revision.base_ops))
                .await?
                .map(|(head, blobs)| (false, (main.clone(), head), blobs)),
            RequestBase::Request { .. } => {
                let base = target.merge(&revision.base_ops, None).await?;
                let head = target.merge(&revision.tree_ops(), None).await?;
                base.and_then(|(base, mut blobs)| {
                    let (head, head_blobs) = head?;
                    blobs.extend(head_blobs);
                    Some((true, (base, head), blobs))
                })
            }
        };
        let Some(merged) = merged else {
            return Ok(RequestDependencyDiff::Failed(TERMINAL_FAILURE));
        };
        merged
    };
    let inputs = DiffInputs {
        versions,
        base_oid: match (main_oid_if_diff_follows_main, stacked) {
            (Some(main_oid), false) => main_oid.clone(),
            _ => recorded.base.review_base_oid().to_owned(),
        },
        head_oid: revision.head_oid.clone(),
    };
    let cached_base = cached_dependency_graph(
        state,
        main_graph.filter(|key| {
            !stacked
                && main_oid.as_deref() == Some(key.head_oid.as_str())
                && inputs.base_oid == key.head_oid
        }),
    )
    .await?;
    let cancellation = ProcessCancellation::new();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let comparison = Comparison {
        target: &target,
        merged: &merged,
        inputs: &inputs,
        guard: Arc::new(guard),
        cancellation,
    };
    Ok(match comparison.diff(trees, cached_base).await {
        Ok((diff, true)) => {
            cache.insert_diff(key, &diff);
            let finished = StoredRequestDependencyDiff {
                head_oid: revision.head_oid.clone(),
                versions: stored_versions(&inputs.versions),
                key: stored_key,
                diff: diff.clone(),
            };
            if let Err(error) = jobs
                .save_request_dependency_diff(incarnation, &request.id, &finished, unix_now()?)
                .await
            {
                tracing::warn!(%error, "request dependency diff could not be saved");
            }
            RequestDependencyDiff::Ready(diff)
        }
        Ok((diff, false)) => RequestDependencyDiff::Incomplete(diff, INCOMPLETE_CHECK),
        Err(error) => RequestDependencyDiff::Failed(classify_failure(&error)),
    })
}

fn stored_versions(versions: &ExtractorVersions) -> String {
    format!("{DIFF_VERSION};{}", versions.canonical_key())
}

pub(crate) async fn diff_new_revisions(
    state: &AppState,
    time_limit: Duration,
    mut stop: StopSignal,
) -> Result<(), ApiError> {
    let versions = stored_versions(&active_extractor_versions());
    let jobs = state.metadata.jobs();
    while !stop.is_set() {
        let now = unix_now()?;
        let pushed_after = now.saturating_sub(EARLY_DIFF_AGE_SECONDS);
        let Some((incarnation, request_id)) = jobs
            .claim_request_dependency_diff(&versions, pushed_after, now)
            .await?
        else {
            break;
        };
        let early_diff = diff_new_revision(state, &incarnation, &request_id);
        let result = tokio::select! {
            result = tokio::time::timeout(time_limit, early_diff) => result,
            () = stop.set() => break,
        };
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(request_id, error = %error.operator_diagnostic(), "early request dependency diff failed");
            }
            Err(_) => {
                tracing::warn!(
                    request_id,
                    "early request dependency diff exceeded its deadline"
                );
            }
        }
    }
    Ok(())
}

async fn diff_new_revision(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request_id: &str,
) -> Result<(), ApiError> {
    let Some(request) = state.metadata.requests().request_by_id(request_id).await? else {
        return Ok(());
    };
    let repositories = state.metadata.repositories();
    let Some(graph_state) = repositories.dependency_graph_state(incarnation).await? else {
        return Ok(());
    };
    let main_graph = graph_state.graph_key.as_ref();
    let config = &graph_state.repo_config;
    request_dependency_diff(state, incarnation, &request, config, main_graph).await?;
    Ok(())
}

impl Target<'_> {
    async fn merge(
        &self,
        ops: &NativeZoneOps,
        overlay: Option<&NativeZoneOps>,
    ) -> Result<Option<(Tree, Blobs)>, ApiError> {
        let request = (ops, &self.revision.base_zone_seqs, overlay);
        let merged = merge_dependency_request(
            self.state,
            self.incarnation,
            self.config,
            request,
            self.seqs,
        )
        .await?;
        Ok(merged
            .ok()
            .map(|(ops, blobs)| (apply(self.main.clone(), &ops), blobs)))
    }
}

struct Comparison<'a> {
    target: &'a Target<'a>,
    merged: &'a Blobs,
    inputs: &'a DiffInputs,
    guard: Arc<OwnedMutexGuard<()>>,
    cancellation: ProcessCancellation,
}

impl Comparison<'_> {
    async fn diff(
        &self,
        (base, head): (Tree, Tree),
        cached_base: Option<Arc<DependencyGraph>>,
    ) -> anyhow::Result<(DependencyGraphDiff, bool)> {
        let head = if base == head {
            None
        } else {
            Some(
                self.analyzed(head, &self.inputs.head_oid, None, None)
                    .await?,
            )
        };
        let cached_base = cached_base.filter(|graph| {
            head.as_ref()
                .is_none_or(|head| head.graph.extractor_versions == graph.extractor_versions)
        });
        let written = head.as_ref().map(|head| &head.snapshot);
        let base = self
            .analyzed(base, &self.inputs.base_oid, written, cached_base)
            .await?;
        let versions = self.inputs.versions.clone();
        let config = self.target.config.clone();
        self.blocking(move || diff_snapshots(&base, head.as_ref(), &versions, &config))
            .await
    }

    async fn analyzed(
        &self,
        tree: Tree,
        commit_oid: &str,
        written: Option<&Snapshot>,
        cached: Option<Arc<DependencyGraph>>,
    ) -> anyhow::Result<AnalyzedSnapshot> {
        let files = native_snapshot_files(tree.into_values());
        let contents = (NativeSource::Request(self.merged), written);
        if let Some(graph) = cached {
            let snapshot = snapshot::materialize(
                self.target.state,
                self.target.incarnation,
                contents,
                (&files, SnapshotInputs::RootSources),
                None,
                self.cancellation.clone(),
            )
            .await?;
            return Ok(AnalyzedSnapshot { snapshot, graph });
        }
        let reading = Reading {
            state: self.target.state,
            incarnation: self.target.incarnation,
            contents,
            files: &files,
            commit_oid,
            held_while_analyzing: self.guard.clone(),
            cancellation: &self.cancellation,
        };
        let (graph, snapshot) = reading.graph().await?;
        let graph = Arc::new(graph);
        Ok(AnalyzedSnapshot { snapshot, graph })
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let guard = self.guard.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            work()
        })
        .await?
    }
}

fn apply(mut tree: Tree, ops: &NativeZoneOps) -> Tree {
    for (zone, op) in ops
        .iter()
        .flat_map(|(zone, ops)| ops.iter().map(move |op| (zone, op)))
    {
        match op {
            DeltaOp::Upsert {
                path,
                mode,
                object_id,
                size_bytes,
            } => {
                let entry = ZoneEntry {
                    path: path.clone(),
                    mode: *mode,
                    object_id: *object_id,
                    size_bytes: *size_bytes,
                };
                tree.insert(path.clone(), (zone.clone(), entry));
            }
            DeltaOp::Delete { path } => {
                tree.remove(path);
            }
        }
    }
    tree
}
