use super::{
    access::NativeRepo,
    storage::{self, Incarnation},
    write::unix_now,
};
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    state::AppState,
};
use scope_domain::views::ZoneId;
use scope_postgres::db::NativeSlabRecord;
use scope_vcs::{CommittedZone, ObjectId, slab_storage_key};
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
    let kek = storage::zone_kek(state, repo, zone);
    let owned_repo_id = repo_id.to_string();
    let owned_incarnation_id = incarnation_id.to_string();
    let sealed = tokio::task::spawn_blocking(move || {
        let repo = Incarnation {
            repo_id: &owned_repo_id,
            incarnation_id: &owned_incarnation_id,
        };
        let mut objects = BTreeMap::<ObjectId, Vec<u8>>::new();
        for (id, sealed) in inline {
            objects.insert(id, storage::open_inline(&kek, repo, &id, &sealed)?);
        }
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

async fn reclaim(state: &AppState, orphans: Vec<NativeSlabRecord>) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let mut reclaimed = 0;
    for slab in orphans {
        let expected = slab_storage_key(
            &slab.repo_id,
            &slab.incarnation_id,
            &slab.zone,
            &slab.slab_id,
        );
        if slab.object_key != expected {
            tracing::warn!(
                repo_id = slab.repo_id,
                slab_id = slab.slab_id,
                "native VCS slab row has a non-canonical object key; leaving it in place"
            );
            continue;
        }
        storage::delete_stored_slab(state, &expected).await?;
        if store.delete_orphan_slab_row(&slab).await? {
            reclaimed += 1;
        }
    }
    Ok(reclaimed)
}

pub(crate) async fn reclaim_orphan_slabs(
    state: &AppState,
    repo_id: &str,
    older_than_unix: i64,
) -> Result<usize, ApiError> {
    let orphans = state
        .metadata
        .native_vcs()
        .list_orphan_slabs(repo_id, older_than_unix)
        .await?;
    reclaim(state, orphans).await
}

pub(crate) async fn reclaim_all_orphan_slabs(
    state: &AppState,
    older_than_unix: i64,
) -> Result<usize, ApiError> {
    let orphans = state
        .metadata
        .native_vcs()
        .list_all_orphan_slabs(older_than_unix, ORPHAN_SLAB_SWEEP_BATCH)
        .await?;
    reclaim(state, orphans).await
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
    pub(crate) fn start_native_vcs_orphan_slab_sweep(&mut self) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_claims_are_exclusive_until_released() {
        let key = || {
            (
                "owner/claims".to_string(),
                "repoi_claims".to_string(),
                "public".to_string(),
            )
        };
        let first = InFlight::claim(key()).unwrap();
        assert!(InFlight::claim(key()).is_none());
        let other_incarnation = (key().0, "repoi_next".to_string(), key().2);
        assert!(InFlight::claim(other_incarnation).is_some());
        drop(first);
        assert!(InFlight::claim(key()).is_some());
    }
}
