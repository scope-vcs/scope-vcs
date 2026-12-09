use super::{
    CancelOnDrop, DiffCommits, RequestDependencyDiff, RevisionSnapshots, UNRECORDED_LANDING,
    cached_dependency_graph, classify_failure, diff_snapshots,
};
use crate::{dependency_analysis::snapshot, error::ApiError, state::AppState};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    requests::{MainComparisonBase, Request},
    views::ZoneId,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::{
    DependencyGraphCacheKey, NativeZoneOps, NativeZoneSeqs, native_snapshot_files,
};
use scope_vcs::{DeltaOp, ZoneEntry};
use std::collections::BTreeMap;

const PRUNED_HISTORY: &str = "Dependency diff is unavailable because Scope pruned the main history this request compares against.";

type Tree = BTreeMap<(ZoneId, ScopePath), ZoneEntry>;

pub(super) async fn request_dependency_diff(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    repo_config: &RepoConfig,
    main_graph: Option<&DependencyGraphCacheKey>,
) -> Result<RequestDependencyDiff, ApiError> {
    let store = state.metadata.native_vcs();
    let repo_id = incarnation.repository_id();
    let (Some(revision), Some(recorded)) = (
        store.latest_request_revision(&request.id).await?,
        state
            .metadata
            .requests()
            .latest_request_revision(&request.id)
            .await?,
    ) else {
        return Ok(RequestDependencyDiff::Pending);
    };
    let current = store.main_state(repo_id).await?;
    let views = repo_config.views();
    let (seqs, main_oid) = if views.is_full(&request.view) {
        let main_oid = current
            .filter(|main| nonzero(&main.zone_seqs) == nonzero(&revision.base_zone_seqs))
            .map(|main| main.main_oid);
        (revision.base_zone_seqs.clone(), main_oid)
    } else {
        match request.main_comparison_base() {
            MainComparisonBase::CurrentMain => match current {
                Some(main) => (main.zone_seqs, Some(main.main_oid)),
                None => return Ok(RequestDependencyDiff::Pending),
            },
            MainComparisonBase::LandedOnto(oid) => {
                let Some(repo_seq) = store.main_state_seq(repo_id, oid).await? else {
                    return Ok(RequestDependencyDiff::Failed(UNRECORDED_LANDING));
                };
                let zones = views
                    .view_zones(views.full())
                    .into_iter()
                    .collect::<Vec<_>>();
                let seqs = store.zone_seqs_at(repo_id, &zones, repo_seq).await?;
                (seqs, Some(oid.to_owned()))
            }
            MainComparisonBase::Unrecorded => {
                return Ok(RequestDependencyDiff::Failed(UNRECORDED_LANDING));
            }
        }
    };
    if store
        .all_zone_heads(repo_id, &[])
        .await?
        .iter()
        .any(|(zone, head)| {
            head.history_floor_seq > 0
                && seqs.get(zone).copied().unwrap_or(0) <= head.history_floor_seq
        })
    {
        return Ok(RequestDependencyDiff::Failed(PRUNED_HISTORY));
    }
    let mut main = Tree::new();
    for (zone, seq) in seqs.iter().filter(|(_, seq)| **seq > 0) {
        for entry in store.zone_entries_at(repo_id, zone, *seq).await? {
            main.insert((zone.clone(), entry.path.clone()), entry);
        }
    }
    let stacked = !revision.base_ops.is_empty();
    let trees = (
        apply(main.clone(), &revision.base_ops),
        apply(main, &revision.tree_ops()),
    );
    let commits = DiffCommits {
        base_oid: match (main_oid, stacked) {
            (Some(main_oid), false) => main_oid,
            _ => recorded.base.review_base_oid().to_owned(),
        },
        head_oid: revision.head_oid.clone(),
    };
    let cached_base = cached_dependency_graph(
        state,
        main_graph.filter(|key| !stacked && key.head_oid == commits.base_oid),
    )
    .await?;
    let cancellation = ProcessCancellation::new();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let snapshots = materialize(state, incarnation, repo_config, trees, &cancellation).await;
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

fn nonzero(seqs: &NativeZoneSeqs) -> BTreeMap<&ZoneId, u64> {
    seqs.iter()
        .filter(|(_, seq)| **seq > 0)
        .map(|(zone, seq)| (zone, *seq))
        .collect()
}

fn apply(mut tree: Tree, ops: &NativeZoneOps) -> Tree {
    for (zone, op) in ops
        .iter()
        .flat_map(|(zone, ops)| ops.iter().map(move |op| (zone, op)))
    {
        let key = (zone.clone(), op.path().clone());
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
                tree.insert(key, entry);
            }
            DeltaOp::Delete { .. } => {
                tree.remove(&key);
            }
        }
    }
    tree
}

async fn materialize(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    config: &RepoConfig,
    (base, head): (Tree, Tree),
    cancellation: &ProcessCancellation,
) -> anyhow::Result<RevisionSnapshots> {
    let files = |tree: Tree| {
        native_snapshot_files(config, tree.into_iter().map(|((zone, _), e)| (zone, e)))
    };
    let changed = base != head;
    let base = snapshot::materialize_native(state, incarnation, &files(base), cancellation.clone())
        .await?;
    let head = if changed {
        let head = files(head);
        Some(snapshot::materialize_native(state, incarnation, &head, cancellation.clone()).await?)
    } else {
        None
    };
    Ok(RevisionSnapshots { base, head })
}
