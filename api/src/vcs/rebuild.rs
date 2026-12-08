use super::{
    access::NativeRepo,
    objects::{References, ZoneObjects},
    storage::{self, StagedObjects},
    write::{random_change_id, unix_now},
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_postgres::db::{NativeCommit, NativePolicyRules, NativeZoneCommit};
use scope_vcs::{DeltaOp, ObjectId, ZoneManifest};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::Mutex;

const REBUILD_AUTHOR: &str = "scope";
const REBUILD_MESSAGE: &str = "Rebuild zones after a visibility policy change";
const REBUILD_BATCH_BYTES: u64 = 64 * 1024 * 1024;

type Misplaced = BTreeMap<ZoneId, BTreeSet<ScopePath>>;

impl NativeRepo {
    fn all_zones(&self) -> Vec<ZoneId> {
        let views = self.repo_config.views();
        views.view_zones(views.full()).into_iter().collect()
    }
}

static REBUILDS: Mutex<()> = Mutex::const_new(());

pub(super) async fn ensure_current_policy(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<(), ApiError> {
    if misplaced_paths(state, repo).await?.is_empty() {
        return Ok(());
    }
    let state = state.clone();
    let repo = repo.clone();
    tokio::spawn(async move {
        let _rebuilding = REBUILDS.lock().await;
        let misplaced = misplaced_paths(&state, &repo).await?;
        if misplaced.is_empty() {
            return Ok(());
        }
        rebuild(&state, &repo, misplaced).await
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("native zone rebuild failed: {error}")))?
}

async fn misplaced_paths(state: &AppState, repo: &NativeRepo) -> Result<Misplaced, ApiError> {
    let store = state.metadata.native_vcs();
    let config = &repo.repo_config;
    let views = config.views();
    let mut misplaced = Misplaced::new();
    for (zone, head) in store.zone_heads(&repo.repo_id, &repo.all_zones()).await? {
        if head.head_seq == 0
            || (!repo.policy_digest.is_empty() && head.policy_digest == repo.policy_digest)
        {
            continue;
        }
        let mut rules = NativePolicyRules::default();
        for rule in &config.files.rules {
            let (base, recursive) = match rule.path.strip_suffix("/**") {
                Some(base) => (base.to_string(), true),
                None => (rule.path.clone(), false),
            };
            match (rule.zone == zone, recursive) {
                (true, true) => rules.recursive_own.push(base),
                (true, false) => rules.exact_own.push(base),
                (false, _) => rules.foreign.push(base),
            }
        }
        for rewrite in &config.history.rewrites {
            if rewrite.action.redacted_zone(views, views, &zone) != zone {
                let base = rewrite.path.strip_suffix("/**").unwrap_or(&rewrite.path);
                rules.foreign.push(base.to_string());
            }
        }
        let paths = if config.files.default != zone || !rules.foreign.is_empty() {
            store
                .zone_policy_candidates(&repo.repo_id, &zone, &rules, config.files.default != zone)
                .await?
                .into_iter()
                .filter(|path| {
                    config.label_for_path(path) != zone
                        || config.history_redacted_zone(path, &zone) != zone
                })
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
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

async fn rebuild(
    state: &AppState,
    repo: &NativeRepo,
    misplaced: Misplaced,
) -> Result<(), ApiError> {
    let store = state.metadata.native_vcs();
    let frontiers = store
        .zone_frontiers(&repo.repo_id, &repo.all_zones())
        .await?;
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
    let staged = stage_moved(state, repo, moved).await?;
    let slabs = staged.slabs.clone();
    let zones = ops
        .into_iter()
        .map(|(zone, ops)| NativeZoneCommit {
            expected_head: frontiers.get(&zone).map_or(0, |frontier| frontier.head_seq),
            zone,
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
                consume_ticket: None,
            },
            misplaced
                .into_iter()
                .map(|(zone, paths)| (zone, paths.into_iter().collect()))
                .collect(),
        )
        .await;
    if let Err(error) = rebuilt {
        storage::discard_unless_ambiguous(state, &slabs, &error).await;
        return Err(error.into());
    }
    Ok(())
}

async fn stage_moved(
    state: &AppState,
    repo: &NativeRepo,
    moved: References,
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
        .published_objects_in(&repo.repo_id, &targets, &ids)
        .await?;
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut batch_bytes = 0_u64;
    for (zone, ids) in moved {
        for (id, size_bytes) in ids {
            if present.contains_key(&(zone.clone(), id)) {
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
        zones: repo.all_zones(),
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
    let loaded = storage::load_objects(state, source, &ids, u64::MAX).await?;
    let mut objects = ZoneObjects::new();
    for (zone, id) in batch {
        let bytes = loaded.get(&id).ok_or_else(|| {
            ApiError::internal_message(format!("native object {id} is missing from every zone"))
        })?;
        objects.entry(zone).or_default().insert(id, bytes.clone());
    }
    storage::stage(state, source.incarnation(), objects).await
}
