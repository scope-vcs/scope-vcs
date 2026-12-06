use super::{storage, write::unix_now};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_vcs::{ObjectId, VcsError, blob_id};
use std::collections::BTreeMap;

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

pub(crate) async fn compact_inline_objects(
    state: &AppState,
    repo_id: &str,
    zone: &ZoneId,
    min_inline_bytes: u64,
) -> Result<CompactionReport, ApiError> {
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
    let kek = storage::zone_kek(state, repo_id, zone);
    let sealed = tokio::task::spawn_blocking(move || storage::seal_slabs(&kek, objects))
        .await
        .map_err(|error| ApiError::internal_message(format!("slab task failed: {error}")))?
        .map_err(storage::vcs_error)?;
    let mut report = CompactionReport::default();
    for (slab, ids) in sealed {
        let write = storage::upload_slab(state, repo_id, zone, slab).await?;
        if let Err(error) = store
            .move_inline_objects_to_slab(repo_id, &write, &ids)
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
    let reclaimed = state
        .metadata
        .native_vcs()
        .reclaim_orphan_slabs(repo_id, older_than_unix)
        .await?;
    for slab in &reclaimed {
        storage::delete_slab(state, &slab.object_key).await;
    }
    Ok(reclaimed.len())
}

async fn maintain(state: &AppState, repo_id: &str, zones: &[ZoneId]) -> Result<(), ApiError> {
    for zone in zones {
        compact_inline_objects(state, repo_id, zone, COMPACT_MIN_INLINE_BYTES).await?;
    }
    reclaim_orphan_slabs(state, repo_id, unix_now()? - ORPHAN_SLAB_GRACE_SECONDS).await?;
    Ok(())
}

pub(super) fn schedule(state: &AppState, repo_id: &str, heads: &BTreeMap<ZoneId, u64>) {
    let due = heads
        .iter()
        .filter(|(_, head)| **head > 0 && **head % COMPACT_EVERY_ZONE_SEQS == 0)
        .map(|(zone, _)| zone.clone())
        .collect::<Vec<_>>();
    if due.is_empty() {
        return;
    }
    let state = state.clone();
    let repo_id = repo_id.to_string();
    tokio::spawn(async move {
        if let Err(error) = maintain(&state, &repo_id, &due).await {
            tracing::warn!(?error, repo_id, "native VCS slab maintenance failed");
        }
    });
}
