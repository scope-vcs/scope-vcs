use super::{
    access::NativeRepo,
    storage::{self, Incarnation},
    write::unix_now,
};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_vcs::{CommittedZone, ObjectId, VcsError, blob_id};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, OnceLock, PoisonError},
};

pub(super) const COMPACT_EVERY_ZONE_SEQS: u64 = 64;
const COMPACT_MIN_INLINE_BYTES: u64 = 1024 * 1024;
const COMPACT_MAX_OBJECTS: u64 = 4096;
const COMPACT_MAX_BYTES: u64 = 64 * 1024 * 1024;
const ORPHAN_SLAB_GRACE_SECONDS: i64 = 60 * 60;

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

pub(crate) async fn compact_inline_objects(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zone: &ZoneId,
    min_inline_bytes: u64,
) -> Result<CompactionReport, ApiError> {
    let repo = Incarnation {
        repo_id,
        incarnation_id,
    };
    let store = state.metadata.native_vcs();
    let inline = store
        .inline_objects(repo_id, zone, COMPACT_MAX_OBJECTS, COMPACT_MAX_BYTES)
        .await?;
    let total = inline
        .iter()
        .map(|(_, bytes)| bytes.len() as u64)
        .sum::<u64>();
    if inline.is_empty() || total < min_inline_bytes {
        return Ok(CompactionReport::default());
    }
    let mut objects = BTreeMap::<ObjectId, Vec<u8>>::new();
    for (id, bytes) in inline {
        if blob_id(&bytes) != id {
            return Err(storage::vcs_error(VcsError::Integrity("inline blob")));
        }
        objects.insert(id, bytes);
    }
    let kek = storage::zone_kek(state, repo, zone);
    let sealed = tokio::task::spawn_blocking(move || storage::seal_slabs(&kek, objects))
        .await
        .map_err(|error| ApiError::internal_message(format!("slab task failed: {error}")))?
        .map_err(storage::vcs_error)?;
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

pub(crate) async fn reclaim_orphan_slabs(
    state: &AppState,
    repo_id: &str,
    older_than_unix: i64,
) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let mut reclaimed = 0;
    for slab in store.list_orphan_slabs(repo_id, older_than_unix).await? {
        storage::delete_stored_slab(state, &slab.object_key).await?;
        if store.delete_orphan_slab_row(repo_id, &slab).await? {
            reclaimed += 1;
        }
    }
    Ok(reclaimed)
}

async fn maintain(
    state: &AppState,
    repo_id: &str,
    incarnation_id: &str,
    zones: &[ZoneId],
) -> Result<(), ApiError> {
    for zone in zones {
        compact_inline_objects(
            state,
            repo_id,
            incarnation_id,
            zone,
            COMPACT_MIN_INLINE_BYTES,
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
