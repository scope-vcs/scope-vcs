use super::{
    access::NativeRepo,
    storage::{self, Incarnation},
    write::unix_now,
};
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    config::NativeHistoryWindow,
    error::ApiError,
    state::AppState,
};
use scope_domain::views::ZoneId;
use scope_postgres::db::{NativeHistoryRetention, NativePendingSlab, NativeSlabRecord};
use scope_vcs::{CommittedZone, slab_storage_key};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, OnceLock, PoisonError},
    time::Duration,
};
use tokio::time::MissedTickBehavior;

pub(super) const COMPACT_EVERY_ZONE_SEQS: u64 = 64;
const COMPACT_MIN_INLINE_BYTES: u64 = 1024 * 1024;
const COMPACT_MAX_OBJECTS: u64 = 4096;
const COMPACT_MAX_BYTES: u64 = 64 * 1024 * 1024;
const ORPHAN_SLAB_GRACE_SECONDS: i64 = 60 * 60;
const ORPHAN_SLAB_SWEEP_BATCH: u64 = 256;
const ORPHAN_SLAB_SWEEP_INTERVAL: Duration = Duration::from_secs(10 * 60);
const HISTORY_ARCHIVE_BATCH: u64 = 64;
const HISTORY_ARCHIVE_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompactionReport {
    pub(crate) slabs: usize,
    pub(crate) objects: usize,
}

type ZoneKey = (String, String, String);

fn in_flight() -> &'static Mutex<HashSet<ZoneKey>> {
    static IN_FLIGHT: OnceLock<Mutex<HashSet<ZoneKey>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(Mutex::default)
}

struct InFlight(ZoneKey);

impl InFlight {
    fn claim(key: ZoneKey) -> Option<Self> {
        let inserted = in_flight()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone());
        inserted.then(|| Self(key))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        in_flight()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

#[cfg(test)]
pub(crate) async fn compact_inline_objects(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    min_inline_bytes: u64,
) -> Result<CompactionReport, ApiError> {
    compact_inline_objects_with_limits(
        state,
        repo_id,
        incarnation_id,
        zone,
        min_inline_bytes,
        COMPACT_MAX_OBJECTS,
        COMPACT_MAX_BYTES,
    )
    .await
}

async fn compact_inline_objects_with_limits(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    min_inline_bytes: u64,
    max_objects: u64,
    max_bytes: u64,
) -> Result<CompactionReport, ApiError> {
    let repo = Incarnation {
        repo_id,
        incarnation_id,
    };
    let store = state.metadata.native_vcs();
    let inline = store
        .inline_objects(repo_id, zone, max_objects, max_bytes)
        .await?;
    let total = inline
        .iter()
        .map(|(_, bytes)| bytes.len() as u64)
        .sum::<u64>();
    if inline.is_empty() || (total < min_inline_bytes && (inline.len() as u64) < max_objects) {
        return Ok(CompactionReport::default());
    }
    let kek = storage::zone_kek(state, repo, zone)?;
    let keys = state.vcs_master_keys.clone();
    let owned_repo_id = repo_id.to_string();
    let owned_incarnation_id = incarnation_id.to_string();
    let sealed = tokio::task::spawn_blocking(move || {
        let repo = Incarnation {
            repo_id: &owned_repo_id,
            incarnation_id: &owned_incarnation_id,
        };
        let items = inline
            .into_iter()
            .map(|(id, sealed)| (kek.zone().clone(), id, sealed));
        let objects = storage::open_inline_batch(&keys, repo, items)?;
        storage::seal_slabs(&kek, objects).map_err(storage::vcs_error)
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("slab task failed: {error}")))??;
    let mut report = CompactionReport::default();
    for (slab, ids) in sealed {
        let write = storage::upload_slab(state, repo, zone, slab).await?;
        if let Err(error) = store
            .move_inline_objects_to_slab(repo_id, incarnation_id, &write, &ids)
            .await
        {
            storage::discard_unless_ambiguous(state, std::slice::from_ref(&write), &error).await;
            return Err(error.into());
        }
        report.slabs += 1;
        report.objects += ids.len();
    }
    Ok(report)
}

fn is_canonical_key(
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    slab_id: &str,
    key: &str,
) -> bool {
    if slab_storage_key(repo_id, incarnation_id, zone, slab_id) == key {
        return true;
    }
    tracing::warn!(
        repo_id,
        slab_id,
        "native VCS slab has a non-canonical object key; leaving it in place"
    );
    false
}

async fn reclaim_pending(
    state: &AppState,
    pending: Vec<NativePendingSlab>,
    cutoff_unix: i64,
) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let mut reclaimed = 0;
    for slab in pending {
        if !is_canonical_key(
            &slab.repo_id,
            &slab.incarnation_id,
            &slab.zone,
            &slab.slab_id,
            &slab.object_key,
        ) {
            continue;
        }
        if !store
            .claim_pending_slab_for_reclaim(&slab, cutoff_unix)
            .await?
        {
            continue;
        }
        storage::delete_stored_slab(state, &slab.object_key).await?;
        if store.delete_pending_slab(&slab.object_key).await? {
            reclaimed += 1;
        }
    }
    Ok(reclaimed)
}

async fn reclaim(
    state: &AppState,
    orphans: Vec<NativeSlabRecord>,
    retired: bool,
) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let mut reclaimed = 0;
    for slab in orphans {
        if !is_canonical_key(
            &slab.repo_id,
            &slab.incarnation_id,
            &slab.zone,
            &slab.slab_id,
            &slab.object_key,
        ) {
            continue;
        }
        if !store.claim_slab_deletion(&slab, retired).await? {
            continue;
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            storage::delete_stored_slab(state, &slab.object_key),
        )
        .await
        .map_err(|_| ApiError::infrastructure_unavailable("native slab deletion timed out"))??;
        if store.delete_pending_slab(&slab.object_key).await? {
            reclaimed += 1;
        }
    }
    Ok(reclaimed)
}

async fn reclaim_expired(
    state: &AppState,
    repo_id: Option<&str>,
    older_than_unix: i64,
    batch: u64,
) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let pending = store
        .expired_pending_slabs(repo_id, older_than_unix, batch)
        .await?;
    let orphans = match repo_id {
        Some(repo_id) => store.list_orphan_slabs(repo_id, older_than_unix).await?,
        None => store.list_all_orphan_slabs(older_than_unix, batch).await?,
    };
    Ok(reclaim_pending(state, pending, older_than_unix).await?
        + reclaim(state, orphans, false).await?)
}

pub(crate) async fn reclaim_retired_slabs(state: &AppState) -> Result<usize, ApiError> {
    let approvals = state
        .native_rollout
        .backups(state.vcs_master_keys.active().key_version());
    if approvals.is_empty() {
        return Ok(0);
    }
    let retired = state
        .metadata
        .native_vcs()
        .expired_retired_slabs(serde_json::to_value(approvals).map_err(ApiError::internal)?)
        .await?;
    reclaim(state, retired, true).await
}

pub(crate) async fn reclaim_orphan_slabs(
    state: &AppState,
    repo_id: &str,
    older_than_unix: i64,
) -> Result<usize, ApiError> {
    reclaim_expired(
        state,
        Some(repo_id),
        older_than_unix,
        ORPHAN_SLAB_SWEEP_BATCH,
    )
    .await
}

pub(crate) async fn reclaim_all_orphan_slabs(
    state: &AppState,
    older_than_unix: i64,
) -> Result<usize, ApiError> {
    reclaim_expired(state, None, older_than_unix, ORPHAN_SLAB_SWEEP_BATCH).await
}

fn retention(window: NativeHistoryWindow) -> Result<NativeHistoryRetention, ApiError> {
    Ok(NativeHistoryRetention {
        keep_seqs: window.keep_seqs,
        older_than_unix: unix_now()?.saturating_sub(window.keep_seconds),
    })
}

pub(crate) async fn archive_zone_history(
    state: &AppState,
    repo_id: &str,
    zone: &ZoneId,
    window: NativeHistoryWindow,
) -> Result<bool, ApiError> {
    if !window.archive || !state.native_rollout.allows(repo_id) {
        return Ok(false);
    }
    super::archive::maintain(state, repo_id, zone, retention(window)?, window.evict).await
}

pub(crate) async fn sweep_history(
    state: &AppState,
    window: NativeHistoryWindow,
) -> Result<usize, ApiError> {
    if !window.archive {
        return Ok(0);
    }
    let approvals = if window.evict {
        state
            .native_rollout
            .backups(state.vcs_master_keys.active().key_version())
    } else {
        Vec::new()
    };
    let candidates = state
        .metadata
        .native_vcs()
        .history_archive_candidates(
            state.native_rollout.repos(),
            serde_json::to_value(approvals).map_err(ApiError::internal)?,
            retention(window)?,
            HISTORY_ARCHIVE_BATCH,
        )
        .await?;
    let mut processed = 0;
    let mut failure = None;
    for (repo_id, zone) in candidates {
        match archive_zone_history(state, &repo_id, &zone, window).await {
            Ok(changed) => processed += usize::from(changed),
            Err(error) => {
                tracing::error!(%repo_id, %zone, ?error, "native archive failed");
                failure = Some(error);
            }
        }
    }
    failure.map_or(Ok(processed), Err)
}

pub(crate) async fn sweep_orphan_slabs(state: &AppState) -> Result<(), ApiError> {
    let reclaimed =
        reclaim_all_orphan_slabs(state, unix_now()? - ORPHAN_SLAB_GRACE_SECONDS).await?;
    tracing::info!(reclaimed, "native VCS orphan slab sweep completed");
    Ok(())
}

pub(crate) async fn drain_inline_objects(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    min_inline_bytes: u64,
    max_objects: u64,
    max_bytes: u64,
) -> Result<CompactionReport, ApiError> {
    let mut total = CompactionReport::default();
    loop {
        let report = compact_inline_objects_with_limits(
            state,
            repo_id,
            incarnation_id,
            zone,
            min_inline_bytes,
            max_objects,
            max_bytes,
        )
        .await?;
        if report.objects == 0 {
            break;
        }
        total.slabs += report.slabs;
        total.objects += report.objects;
        tokio::task::yield_now().await;
    }
    Ok(total)
}

async fn maintain(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zones: &[ZoneId],
) -> Result<(), ApiError> {
    for zone in zones {
        drain_inline_objects(
            state,
            repo_id,
            incarnation_id,
            zone,
            COMPACT_MIN_INLINE_BYTES,
            COMPACT_MAX_OBJECTS,
            COMPACT_MAX_BYTES,
        )
        .await?;
        if let Err(error) =
            archive_zone_history(state, repo_id, zone, state.native_vcs_history).await
        {
            tracing::error!(repo_id, %zone, ?error, "native archive failed");
        }
    }
    reclaim_orphan_slabs(state, repo_id, unix_now()? - ORPHAN_SLAB_GRACE_SECONDS).await?;
    Ok(())
}

pub(super) fn schedule(
    state: &AppState,
    repo: &NativeRepo,
    committed: &BTreeMap<ZoneId, CommittedZone>,
) {
    let claimed = committed
        .iter()
        .filter(|(_, zone)| zone.zone_seq > 0 && zone.zone_seq % COMPACT_EVERY_ZONE_SEQS == 0)
        .filter_map(|(zone, _)| {
            let key = (
                repo.repo_id.clone(),
                repo.incarnation_id.clone(),
                zone.as_str().to_string(),
            );
            InFlight::claim(key).map(|guard| (zone.clone(), guard))
        })
        .collect::<Vec<_>>();
    if claimed.is_empty() {
        return;
    }
    let state = state.clone();
    let repo_id = repo.repo_id.clone();
    let incarnation_id = repo.incarnation_id.clone();
    tokio::spawn(async move {
        let zones = claimed
            .iter()
            .map(|(zone, _)| zone.clone())
            .collect::<Vec<_>>();
        if let Err(error) = maintain(&state, &repo_id, &incarnation_id, &zones).await {
            tracing::warn!(?error, repo_id, "native VCS slab maintenance failed");
        }
        drop(claimed);
    });
}

impl BackgroundWork {
    pub(crate) fn start_native_vcs_maintenance(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "native VCS history archive",
                cadence: Cadence::Fixed {
                    period: HISTORY_ARCHIVE_INTERVAL,
                    missed_ticks: MissedTickBehavior::Delay,
                },
                readiness: Readiness::Ungated,
            },
            |state| async move {
                let processed = sweep_history(&state, state.native_vcs_history).await?;
                tracing::debug!(processed, "native VCS history archive completed");
                Ok(())
            },
        );
        self.spawn(
            BackgroundLoop {
                name: "native VCS orphan slab sweep",
                cadence: Cadence::Fixed {
                    period: ORPHAN_SLAB_SWEEP_INTERVAL,
                    missed_ticks: MissedTickBehavior::Burst,
                },
                readiness: Readiness::Ungated,
            },
            |state| async move {
                sweep_orphan_slabs(&state).await?;
                Ok(())
            },
        );
    }
}
