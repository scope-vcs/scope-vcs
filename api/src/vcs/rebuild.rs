use super::{
    access::NativeRepo,
    keyed_locks::KeyedLocks,
    objects::{References, ZoneObjects},
    storage::{self, StagedObjects},
    write::{notify_repo_change, random_change_id, unix_now},
};
use crate::{error::ApiError, repo_events::RepoChangeReason, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::{
    db::{NativeCommit, NativePolicyRules, NativeZoneCommit, VisibilityChange, VisibilityDecision},
    error::{PostgresError, PostgresErrorKind},
};
use scope_vcs::{DeltaOp, ObjectId, ZoneManifest};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};
use tokio::sync::Mutex;

pub(super) const REBUILD_AUTHOR: &str = "scope";
const REBUILD_MESSAGE: &str = "Rebuild zones after a visibility policy change";
const REBUILD_BATCH_BYTES: u64 = 64 * 1024 * 1024;
const REBUILD_ATTEMPTS: usize = 3;

type Misplaced = BTreeMap<ZoneId, BTreeSet<ScopePath>>;

impl NativeRepo {
    fn all_zones(&self) -> Vec<ZoneId> {
        let views = self.repo_config.views();
        views.view_zones(views.full()).into_iter().collect()
    }
}

pub(crate) fn repo_rebuild_lock(repo_id: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<KeyedLocks> = OnceLock::new();
    LOCKS.get_or_init(KeyedLocks::default).get(repo_id)
}

enum RebuildError {
    Conflict(PostgresError),
    Api(ApiError),
}

impl From<ApiError> for RebuildError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<PostgresError> for RebuildError {
    fn from(error: PostgresError) -> Self {
        if error.kind == PostgresErrorKind::Conflict {
            Self::Conflict(error)
        } else {
            Self::Api(error.into())
        }
    }
}

async fn ensure_unchanged(state: &AppState, repo: &NativeRepo) -> Result<(), ApiError> {
    Ok(state
        .metadata
        .native_vcs()
        .ensure_repository_unchanged(&repo.repo_id, &repo.incarnation_id, &repo.policy_digest)
        .await?)
}

pub(super) async fn read_unchanged<T>(
    state: &AppState,
    repo: &NativeRepo,
    read: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    let read = read.await;
    ensure_unchanged(state, repo).await?;
    read
}

pub(super) async fn ensure_current_policy(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<(), ApiError> {
    let rebuilt = rebuild_misplaced(state, repo).await;
    if rebuilt.is_err() {
        ensure_unchanged(state, repo).await?;
    }
    rebuilt
}

pub(super) async fn is_current(state: &AppState, repo: &NativeRepo) -> Result<bool, ApiError> {
    Ok(misplaced_paths(state, repo).await?.is_empty())
}

async fn rebuild_misplaced(state: &AppState, repo: &NativeRepo) -> Result<(), ApiError> {
    if misplaced_paths(state, repo).await?.is_empty() {
        return Ok(());
    }
    let state = state.clone();
    let repo = repo.clone();
    tokio::spawn(async move {
        let lock = repo_rebuild_lock(&repo.repo_id);
        let _rebuilding = lock.lock().await;
        for attempt in 1..=REBUILD_ATTEMPTS {
            let misplaced = misplaced_paths(&state, &repo).await?;
            if misplaced.is_empty() {
                return Ok(());
            }
            match rebuild(&state, &repo, misplaced,None).await {
                Ok(()) => return Ok(()),
                Err(RebuildError::Conflict(error)) if attempt == REBUILD_ATTEMPTS => {
                    return Err(error.into());
                }
                Err(RebuildError::Conflict(error)) => {
                    tracing::debug!(%error, attempt, "native zone rebuild raced another change; retrying");
                }
                Err(RebuildError::Api(error)) => return Err(error),
            }
        }
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("native zone rebuild failed: {error}")))?
}

async fn misplaced_paths(state: &AppState, repo: &NativeRepo) -> Result<Misplaced, ApiError> {
    let store = state.metadata.native_vcs();
    let configured_zones = repo.all_zones();
    let configured_set = configured_zones.iter().cloned().collect::<BTreeSet<_>>();
    let mut misplaced = Misplaced::new();
    for (zone, head) in store
        .all_zone_heads(&repo.repo_id, &configured_zones)
        .await?
    {
        if head.head_seq == 0
            || (!repo.policy_digest.is_empty() && head.policy_digest == repo.policy_digest)
        {
            continue;
        }
        let paths = if !configured_set.contains(&zone) {
            store
                .zone_policy_candidates(&repo.repo_id, &zone, &NativePolicyRules::default(), true)
                .await?
                .into_iter()
                .collect::<BTreeSet<_>>()
        } else {
            misplaced_in_zone(state, repo, &zone).await?
        };
        if !paths.is_empty() {
            misplaced.insert(zone, paths);
        } else if !repo.policy_digest.is_empty()
            && let Err(error) = store
                .mark_policy_digest(&repo.repo_id, &zone, head.head_seq, &repo.policy_digest)
                .await
        {
            tracing::warn!(%error, %zone, "failed to record the native zone policy digest");
        }
    }
    Ok(misplaced)
}

pub(super) async fn misplaced_in_zone(
    state: &AppState,
    repo: &NativeRepo,
    zone: &ZoneId,
) -> Result<BTreeSet<ScopePath>, ApiError> {
    let store = state.metadata.native_vcs();
    let config = &repo.repo_config;
    let views = config.views();
    let mut rules = NativePolicyRules::default();
    for rule in &config.files.rules {
        let (base, recursive) = match rule.path.strip_suffix("/**") {
            Some(base) => (base.to_string(), true),
            None => (rule.path.clone(), false),
        };
        match (&rule.zone == zone, recursive) {
            (true, true) => rules.recursive_own.push(base),
            (true, false) => rules.exact_own.push(base),
            (false, _) => rules.foreign.push(base),
        }
    }
    for rewrite in &config.history.rewrites {
        if rewrite.action.redacted_zone(views, views, zone) != *zone {
            let base = rewrite.path.strip_suffix("/**").unwrap_or(&rewrite.path);
            rules.foreign.push(base.to_string());
        }
    }
    Ok(
        if config.files.default != *zone || !rules.foreign.is_empty() {
            store
                .zone_policy_candidates(&repo.repo_id, zone, &rules, config.files.default != *zone)
                .await?
                .into_iter()
                .filter(|path| {
                    config.label_for_path(path) != *zone
                        || config.history_redacted_zone(path, zone) != *zone
                })
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        },
    )
}

pub(crate) async fn visibility_changes(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<Vec<VisibilityChange>, ApiError> {
    let mut changes = Vec::new();
    let store = state.metadata.native_vcs();
    let frontiers = store
        .all_zone_frontiers(&repo.repo_id, &repo.all_zones())
        .await?;
    for (zone, frontier) in frontiers {
        if frontier.head_seq == 0 {
            continue;
        }
        let paths = misplaced_in_zone(state, repo, &zone).await?;
        if paths.is_empty() {
            continue;
        }
        let mut live = BTreeSet::new();
        if let Some(bytes) = frontier.manifest {
            let manifest = ZoneManifest::decode_canonical(&bytes).map_err(ApiError::internal)?;
            live.extend(manifest.into_entries().into_iter().map(|entry| entry.path));
        }
        for path in paths {
            changes.push(VisibilityChange {
                before: zone.clone(),
                after: repo.repo_config.label_for_path(&path),
                history_only: !live.contains(&path),
                path,
            });
        }
    }
    Ok(changes)
}

pub(crate) async fn apply_visibility(
    state: &AppState,
    repo: &NativeRepo,
    changes: &[VisibilityChange],
    decision: &VisibilityDecision<'_>,
) -> Result<(), ApiError> {
    let mut misplaced = Misplaced::new();
    for change in changes {
        misplaced
            .entry(change.before.clone())
            .or_default()
            .insert(change.path.clone());
    }
    rebuild(state, repo, misplaced, Some(decision))
        .await
        .map_err(|error| match error {
            RebuildError::Api(error) => error,
            RebuildError::Conflict(error) => error.into(),
        })
}

async fn rebuild(
    state: &AppState,
    repo: &NativeRepo,
    misplaced: Misplaced,
    decision: Option<&VisibilityDecision<'_>>,
) -> Result<(), RebuildError> {
    let store = state.metadata.native_vcs();
    let frontiers = store
        .all_zone_frontiers(&repo.repo_id, &repo.all_zones())
        .await?;
    let source_zones = frontiers.keys().cloned().collect::<Vec<_>>();
    let mut ops = BTreeMap::<ZoneId, Vec<DeltaOp>>::new();
    let mut moved = References::new();
    for (zone, paths) in &misplaced {
        ops.entry(zone.clone()).or_default();
        let Some(bytes) = frontiers
            .get(zone)
            .and_then(|frontier| frontier.manifest.as_ref())
        else {
            continue;
        };
        let manifest = ZoneManifest::decode_canonical(bytes).map_err(|error| {
            ApiError::internal_message(format!("stored zone manifest is unreadable: {error}"))
        })?;
        for entry in manifest.into_entries() {
            if !paths.contains(&entry.path) {
                continue;
            }
            let target = repo.repo_config.label_for_path(&entry.path);
            if target != *zone {
                moved
                    .entry(target.clone())
                    .or_default()
                    .insert(entry.object_id, entry.size_bytes);
            }
            ops.entry(target).or_default().push(DeltaOp::Upsert {
                path: entry.path,
                mode: entry.mode,
                object_id: entry.object_id,
                size_bytes: entry.size_bytes,
            });
        }
    }
    let staged = stage_moved(state, repo, moved, source_zones).await?;
    let slabs = staged.slabs.clone();
    let zones = ops
        .into_iter()
        .map(|(zone, ops)| NativeZoneCommit {
            expected_head: frontiers.get(&zone).map_or(0, |frontier| frontier.head_seq),
            zone,
            history_base_seq: None,
            ops,
        })
        .collect();
    let rebuilt = store
        .rebuild_zones(
            NativeCommit {
                repo_id: repo.repo_id.clone(),
                incarnation_id: repo.incarnation_id.clone(),
                repo_config: repo.repo_config.clone(),
                change_id: random_change_id()?,
                author_id: REBUILD_AUTHOR.to_string(),
                message: REBUILD_MESSAGE.to_string(),
                occurred_at_unix: unix_now()?,
                policy_digest: repo.policy_digest.clone(),
                zones,
                slabs: staged.slabs,
                objects: staged.objects,
            },
            misplaced
                .into_iter()
                .map(|(zone, paths)| (zone, paths.into_iter().collect()))
                .collect(),
            decision,
        )
        .await;
    if let Err(error) = rebuilt {
        storage::discard_unless_ambiguous(state, &slabs, &error).await;
        return Err(error.into());
    }
    notify_repo_change(state, repo, RepoChangeReason::ConfigApplied).await;
    Ok(())
}

async fn stage_moved(
    state: &AppState,
    repo: &NativeRepo,
    moved: References,
    source_zones: Vec<ZoneId>,
) -> Result<StagedObjects, ApiError> {
    let targets = moved.keys().cloned().collect::<Vec<_>>();
    let ids = moved
        .values()
        .flat_map(|ids| ids.keys().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let present = state
        .metadata
        .native_vcs()
        .stored_objects(&repo.repo_id, &targets, &ids, false)
        .await?
        .into_iter()
        .map(|object| (object.zone, object.object_id))
        .collect::<BTreeSet<_>>();
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut batch_bytes = 0_u64;
    for (zone, ids) in moved {
        for (id, size_bytes) in ids {
            if present.contains(&(zone.clone(), id)) {
                continue;
            }
            if !batch.is_empty() && batch_bytes.saturating_add(size_bytes) > REBUILD_BATCH_BYTES {
                batches.push(std::mem::take(&mut batch));
                batch_bytes = 0;
            }
            batch_bytes = batch_bytes.saturating_add(size_bytes);
            batch.push((zone.clone(), id));
        }
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    let source = NativeRepo {
        zones: source_zones,
        ..repo.clone()
    };
    let mut staged = StagedObjects::default();
    for batch in batches {
        match stage_batch(state, &source, batch).await {
            Ok(next) => {
                staged.slabs.extend(next.slabs);
                staged.objects.extend(next.objects);
            }
            Err(error) => {
                storage::discard(state, &staged.slabs).await;
                return Err(error);
            }
        }
    }
    Ok(staged)
}

async fn stage_batch(
    state: &AppState,
    source: &NativeRepo,
    batch: Vec<(ZoneId, ObjectId)>,
) -> Result<StagedObjects, ApiError> {
    let ids = batch
        .iter()
        .map(|(_, id)| *id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let loaded = storage::load_objects(state, source, &ids, u64::MAX, true).await?;
    let mut objects = ZoneObjects::new();
    for (zone, id) in batch {
        let bytes = loaded.get(&id).ok_or_else(|| {
            ApiError::internal_message(format!("native object {id} is missing from every zone"))
        })?;
        objects.entry(zone).or_default().insert(id, bytes.clone());
    }
    storage::stage(state, source.incarnation(), objects).await
}
