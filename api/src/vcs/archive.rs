use super::storage::{self, Incarnation};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_postgres::db::{NativeArchiveLocation, NativeHistoryRetention, NativeHistorySegment};
use scope_vcs::{SlabReader, SlabWriter, VcsError, blob_id, slab_storage_key};

async fn read_segment(
    state: &AppState,
    location: &NativeArchiveLocation,
) -> Result<Vec<u8>, ApiError> {
    let repo = Incarnation {
        repo_id: &location.repo_id,
        incarnation_id: &location.incarnation_id,
    };
    let expected = slab_storage_key(
        repo.repo_id,
        repo.incarnation_id,
        &location.zone,
        &location.slab_id,
    );
    if expected != location.object_key {
        return Err(ApiError::internal_message(
            "noncanonical native history location",
        ));
    }
    let kek = storage::reader_kek(
        &state.vcs_master_keys,
        repo,
        &location.zone,
        location.key_version,
    )?;
    let bytes =
        super::slab_reads::read_slab_bytes(state.object_backend.as_ref(), &expected).await?;
    if bytes.len() as u64 != location.stored_bytes {
        return Err(ApiError::internal_message(
            "native history segment length mismatch",
        ));
    }
    let digest = location.digest;
    let version = location.key_version;
    let slab_id = location.slab_id.clone();
    tokio::task::spawn_blocking(move || {
        let reader = SlabReader::open(&bytes, &kek)?;
        if hex::encode(reader.slab_id()) != slab_id || kek.key_version() != version {
            return Err(VcsError::Integrity("history segment identity"));
        }
        reader
            .read_object(&digest)?
            .filter(|raw| blob_id(raw) == digest)
            .ok_or(VcsError::Integrity("history segment content"))
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("history read failed: {error}")))?
    .map_err(storage::vcs_error)
}

async fn verify_references(
    state: &AppState,
    segment: &NativeHistorySegment,
) -> Result<(), ApiError> {
    const BATCH_BYTES: u64 = 64 * 1024 * 1024;
    let repo = Incarnation {
        repo_id: &segment.repo_id,
        incarnation_id: &segment.incarnation_id,
    };
    let zones = std::slice::from_ref(&segment.zone);
    let references = segment.references();
    let mut pending = references.iter().peekable();
    while pending.peek().is_some() {
        let mut ids = Vec::new();
        let mut total = 0_u64;
        while let Some((&id, &size)) = pending.peek().copied() {
            if ids.len() == 256 || (!ids.is_empty() && total.saturating_add(size) > BATCH_BYTES) {
                break;
            }
            pending.next();
            ids.push(id);
            total += size;
        }
        let loaded = storage::load_zone_objects(
            state,
            (repo, zones),
            &ids,
            total,
            false,
            storage::SlabRead::FromBucket,
        )
        .await?;
        for id in ids {
            if loaded.get(&id).map(|b| b.len() as u64) != Some(references[&id]) {
                return Err(ApiError::internal_message(
                    "missing native history object or incorrect size",
                ));
            }
        }
    }
    Ok(())
}

async fn publish(state: &AppState, segment: NativeHistorySegment) -> Result<(), ApiError> {
    let repo = Incarnation {
        repo_id: &segment.repo_id,
        incarnation_id: &segment.incarnation_id,
    };
    let kek = storage::zone_kek(state, repo, &segment.zone)?;
    let raw = segment.encode()?;
    let digest = blob_id(&raw);
    let sealed = storage::blocking("history write failed", move || {
        let mut writer = SlabWriter::new(&kek)?;
        writer.append(digest, &raw)?;
        writer.seal()
    })
    .await?
    .map_err(storage::vcs_error)?;
    let slab = storage::upload_slab(state, repo, &segment.zone, sealed).await?;
    let location = NativeArchiveLocation {
        repo_id: segment.repo_id.clone(),
        incarnation_id: segment.incarnation_id.clone(),
        zone: segment.zone.clone(),
        first_seq: segment.base_seq + 1,
        last_seq: segment.last_seq,
        digest,
        object_key: slab.object_key.clone(),
        slab_id: slab.slab_id.clone(),
        key_version: slab.key_version,
        evicted: false,
        stored_bytes: slab.compressed_bytes,
    };
    read_segment(state, &location).await?;
    verify_references(state, &segment).await?;
    state
        .metadata
        .native_vcs()
        .publish_history_segment(&segment, &slab, digest)
        .await?;
    tracing::info!(repo_id=repo.repo_id, zone=%segment.zone, through=segment.last_seq, bytes=slab.compressed_bytes, "published native history segment");
    Ok(())
}

pub(super) async fn maintain(
    state: &AppState,
    repo_id: &str,
    zone: &ZoneId,
    retention: NativeHistoryRetention,
    evict: bool,
) -> Result<bool, ApiError> {
    let store = state.metadata.native_vcs();
    if let Some(segment) = store.next_history_segment(repo_id, zone, retention).await? {
        publish(state, segment).await?;
        return Ok(true);
    }
    if evict
        && let Some(location) = store
            .history_segments(repo_id, zone, 0, true)
            .await?
            .first()
    {
        let Some(restore) = state.native_rollout.verified(
            &location.repo_id,
            &location.incarnation_id,
            state.vcs_master_keys.active().key_version(),
        ) else {
            return Ok(false);
        };
        if restore
            .archived_through
            .get(zone.as_str())
            .copied()
            .unwrap_or_default()
            < location.last_seq
        {
            return Ok(false);
        }
        let bytes = read_segment(state, location).await?;
        let verified = store.verify_history_segment(location, &bytes).await?;
        verify_references(state, &verified).await?;
        store.evict_history_segment(location, &verified).await?;
        tracing::info!(repo_id, %zone, through=location.last_seq, "evicted verified historical operations");
        return Ok(true);
    }
    Ok(false)
}
