use super::{
    analyzer::{active_extractor_versions, analyze_snapshot},
    cache::DiffLookup,
    snapshot::{self, DeterministicSnapshotError, Snapshot},
};
use crate::{error::ApiError, state::AppState, vcs::merge_dependency_request};
use scope_dependency_analyzer::discover_js_ts_roots;
use scope_domain::{
    dependency_analysis::{DependencyAnalysisError, ExtractorVersions},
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
    native_snapshot_files,
};
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry, native_empty_main_oid};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

const TERMINAL_FAILURE: &str = "Dependency diff cannot analyze this request.";
const RETRYABLE_FAILURE: &str = "Dependency diff could not finish. Try again later.";
const UNRECORDED_LANDING: &str = "Dependency diff is unavailable because Scope did not record which main commit this request landed onto.";

pub(crate) enum RequestDependencyDiff {
    Pending,
    Ready(DependencyGraphDiff),
    Unavailable(&'static str),
    Failed(&'static str),
}

struct RevisionSnapshots {
    base: Snapshot,
    head: Option<Snapshot>,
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

fn diff_snapshots(
    snapshots: RevisionSnapshots,
    cached_base: Option<Arc<DependencyGraph>>,
    inputs: &DiffInputs,
    config: &RepoConfig,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<(DependencyGraphDiff, bool)> {
    let head = snapshots
        .head
        .as_ref()
        .map(|snapshot| {
            analyze_snapshot(snapshot, &inputs.head_oid, cancellation)
                .map(|graph| (snapshot, graph))
        })
        .transpose()?;
    let base_graph = match cached_base.filter(|graph| {
        head.as_ref()
            .is_none_or(|(_, head)| head.extractor_versions == graph.extractor_versions)
    }) {
        Some(graph) => graph,
        None => Arc::new(analyze_snapshot(
            &snapshots.base,
            &inputs.base_oid,
            cancellation,
        )?),
    };
    let base_roots = graph_roots(&base_graph, &snapshots.base, config);
    let (head_graph, head_roots) = match &head {
        Some((snapshot, graph)) => (graph, graph_roots(graph, snapshot, config)),
        None => (base_graph.as_ref(), base_roots.clone()),
    };
    let cacheable = head_graph.extractor_versions == inputs.versions
        && base_graph.extractor_versions == inputs.versions;
    let diff = diff_dependency_graphs(&base_graph, head_graph, config, &base_roots, &head_roots)?;
    Ok((diff, cacheable))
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
    let key = Sha256::digest(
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
    let snapshots = target.materialize(trees, &merged, &cancellation).await;
    let config = repo_config.clone();
    let (_guard, result) = tokio::task::spawn_blocking(move || {
        let result = snapshots.and_then(|snapshots| {
            diff_snapshots(snapshots, cached_base, &inputs, &config, &cancellation)
        });
        (guard, result)
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(match result {
        Ok((diff, cacheable)) => {
            if cacheable {
                cache.insert_diff(key, &diff);
            }
            RequestDependencyDiff::Ready(diff)
        }
        Err(error) => RequestDependencyDiff::Failed(classify_failure(&error)),
    })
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

    async fn materialize(
        &self,
        (base, head): (Tree, Tree),
        merged: &Blobs,
        cancellation: &ProcessCancellation,
    ) -> anyhow::Result<RevisionSnapshots> {
        let changed = base != head;
        let snapshot = |tree: Tree| async {
            let files = native_snapshot_files(tree.into_values());
            let cancellation = cancellation.clone();
            snapshot::materialize_native(self.state, self.incarnation, merged, &files, cancellation)
                .await
        };
        let base = snapshot(base).await?;
        let head = if changed {
            Some(snapshot(head).await?)
        } else {
            None
        };
        Ok(RevisionSnapshots { base, head })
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
