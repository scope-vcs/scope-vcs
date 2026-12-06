use super::objects::ZoneObjects;
use crate::{error::ApiError, state::AppState};
use axum::body::Bytes;
use scope_domain::views::ZoneId;
use scope_postgres::{
    db::{NativeObjectLocation, NativeObjectPayload, NativeObjectWrite, NativeSlabWrite},
    error::{PostgresError, PostgresErrorKind},
};
use scope_vcs::{
    INLINE_UPLOAD_LIMIT_BYTES, ObjectId, SealedSlab, SlabReader, SlabWriter, VcsError, ZoneKek,
    blob_id, derive_zone_kek, slab_storage_key,
};
use std::collections::BTreeMap;
use tokio::io::AsyncReadExt as _;

const MAX_SLAB_READ_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub(super) struct StagedObjects {
    pub(super) slabs: Vec<NativeSlabWrite>,
    pub(super) objects: Vec<NativeObjectWrite>,
}

pub(super) fn vcs_error(error: VcsError) -> ApiError {
    ApiError::internal_message(format!("native VCS storage failed: {error}"))
}

fn backend_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::infrastructure_unavailable(format!("native VCS object storage failed: {error}"))
}

pub(super) fn zone_kek(state: &AppState, repo_id: &str, zone: &ZoneId) -> ZoneKek {
    derive_zone_kek(&state.vcs_master_key, repo_id, zone)
}

pub(super) async fn stage(
    state: &AppState,
    repo_id: &str,
    blobs: ZoneObjects,
) -> Result<StagedObjects, ApiError> {
    let total = blobs
        .values()
        .flat_map(BTreeMap::values)
        .map(|bytes| bytes.len() as u64)
        .sum::<u64>();
    if total <= INLINE_UPLOAD_LIMIT_BYTES {
        let objects = blobs
            .into_iter()
            .flat_map(|(zone, objects)| {
                objects
                    .into_iter()
                    .map(move |(object_id, bytes)| NativeObjectWrite {
                        zone: zone.clone(),
                        object_id,
                        size_bytes: bytes.len() as u64,
                        payload: NativeObjectPayload::Inline(bytes),
                    })
            })
            .collect();
        return Ok(StagedObjects {
            slabs: Vec::new(),
            objects,
        });
    }
    let mut staged = StagedObjects::default();
    if let Err(error) = stage_slabs(state, repo_id, blobs, &mut staged).await {
        discard(state, &staged.slabs).await;
        return Err(error);
    }
    Ok(staged)
}

async fn stage_slabs(
    state: &AppState,
    repo_id: &str,
    blobs: ZoneObjects,
    staged: &mut StagedObjects,
) -> Result<(), ApiError> {
    for (zone, objects) in blobs {
        let kek = zone_kek(state, repo_id, &zone);
        let sizes = objects
            .iter()
            .map(|(id, bytes)| (*id, bytes.len() as u64))
            .collect::<BTreeMap<_, _>>();
        let sealed = tokio::task::spawn_blocking(move || seal_slabs(&kek, objects))
            .await
            .map_err(|error| ApiError::internal_message(format!("slab task failed: {error}")))?
            .map_err(vcs_error)?;
        for (slab, ids) in sealed {
            let write = upload_slab(state, repo_id, &zone, slab).await?;
            staged
                .objects
                .extend(ids.into_iter().map(|object_id| NativeObjectWrite {
                    zone: zone.clone(),
                    object_id,
                    size_bytes: sizes.get(&object_id).copied().unwrap_or(0),
                    payload: NativeObjectPayload::Slab(write.slab_id.clone()),
                }));
            staged.slabs.push(write);
        }
    }
    Ok(())
}

pub(super) async fn upload_slab(
    state: &AppState,
    repo_id: &str,
    zone: &ZoneId,
    slab: SealedSlab,
) -> Result<NativeSlabWrite, ApiError> {
    let slab_id = hex::encode(slab.slab_id);
    let object_key = slab_storage_key(repo_id, zone, &slab_id);
    let compressed_bytes = slab.bytes.len() as u64;
    if let Err(error) = state
        .object_backend
        .put(&object_key, Bytes::from(slab.bytes))
        .await
    {
        delete_slab(state, &object_key).await;
        return Err(backend_error(error));
    }
    Ok(NativeSlabWrite {
        zone: zone.clone(),
        slab_id,
        object_key,
        key_version: slab.key_version,
        compressed_bytes,
    })
}

pub(super) async fn discard(state: &AppState, slabs: &[NativeSlabWrite]) {
    for slab in slabs {
        delete_slab(state, &slab.object_key).await;
    }
}

fn is_definitively_rolled_back(kind: PostgresErrorKind) -> bool {
    matches!(
        kind,
        PostgresErrorKind::Conflict
            | PostgresErrorKind::InvalidInput
            | PostgresErrorKind::NotFound
            | PostgresErrorKind::PermissionDenied
            | PostgresErrorKind::Deadlock
            | PostgresErrorKind::SerializationFailure
    )
}

pub(super) async fn discard_unless_ambiguous(
    state: &AppState,
    slabs: &[NativeSlabWrite],
    error: &PostgresError,
) {
    if !is_definitively_rolled_back(error.kind) {
        tracing::warn!(
            %error,
            slabs = slabs.len(),
            "native VCS commit outcome is unknown; keeping staged slabs"
        );
        return;
    }
    discard(state, slabs).await;
}

pub(super) async fn delete_slab(state: &AppState, object_key: &str) {
    if let Err(error) = state.object_backend.delete(object_key).await {
        tracing::warn!(%error, object_key, "failed to delete an uncommitted native VCS slab");
    }
}

pub(super) fn seal_slabs(
    kek: &ZoneKek,
    objects: BTreeMap<ObjectId, Vec<u8>>,
) -> Result<Vec<(SealedSlab, Vec<ObjectId>)>, VcsError> {
    let mut sealed = Vec::new();
    let mut writer = SlabWriter::new(kek)?;
    let mut ids = Vec::new();
    for (id, bytes) in objects {
        if writer.should_seal() {
            let full = std::mem::replace(&mut writer, SlabWriter::new(kek)?);
            sealed.push((full.seal()?, std::mem::take(&mut ids)));
        }
        writer.append(id, &bytes)?;
        ids.push(id);
    }
    sealed.push((writer.seal()?, ids));
    Ok(sealed)
}

pub(super) async fn read_slab_bytes(
    state: &AppState,
    object_key: &str,
) -> Result<Vec<u8>, ApiError> {
    let reader = state
        .object_backend
        .read(object_key)
        .await
        .map_err(backend_error)?;
    let mut bytes = Vec::new();
    reader
        .take(MAX_SLAB_READ_BYTES)
        .read_to_end(&mut bytes)
        .await
        .map_err(backend_error)?;
    Ok(bytes)
}

pub(super) async fn open_slab(
    state: &AppState,
    repo_id: &str,
    zone: &ZoneId,
    object_key: &str,
    wanted: Option<Vec<ObjectId>>,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let bytes = read_slab_bytes(state, object_key).await?;
    let kek = zone_kek(state, repo_id, zone);
    tokio::task::spawn_blocking(move || {
        let reader = SlabReader::open(bytes.as_slice(), &kek)?;
        let ids = wanted.unwrap_or_else(|| reader.objects().map(|(id, _)| *id).collect());
        let mut objects = BTreeMap::new();
        for (id, payload) in reader.read_objects(&ids)? {
            if blob_id(&payload) != id {
                return Err(VcsError::Integrity("slab blob"));
            }
            objects.insert(id, payload);
        }
        Ok(objects)
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("slab task failed: {error}")))?
    .map_err(vcs_error)
}

pub(super) async fn load_objects(
    state: &AppState,
    repo_id: &str,
    zones: &[ZoneId],
    ids: &[ObjectId],
    max_bytes: u64,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let stored = state
        .metadata
        .native_vcs()
        .published_objects(repo_id, zones, ids)
        .await?;
    let mut sizes = BTreeMap::new();
    for object in &stored {
        sizes.insert(object.object_id, object.size_bytes);
    }
    if sizes.values().sum::<u64>() > max_bytes {
        return Err(ApiError::payload_too_large(format!(
            "a native object fetch can return at most {max_bytes} bytes; request fewer objects"
        )));
    }
    let mut loaded = BTreeMap::new();
    let mut by_slab = BTreeMap::<(ZoneId, String), Vec<ObjectId>>::new();
    for object in stored {
        match object.location {
            NativeObjectLocation::Inline(bytes) => {
                if blob_id(&bytes) != object.object_id {
                    return Err(vcs_error(VcsError::Integrity("inline blob")));
                }
                loaded.insert(object.object_id, bytes);
            }
            NativeObjectLocation::Slab { object_key, .. } => {
                by_slab
                    .entry((object.zone, object_key))
                    .or_default()
                    .push(object.object_id);
            }
        }
    }
    for ((zone, object_key), mut wanted) in by_slab {
        wanted.retain(|id| !loaded.contains_key(id));
        if wanted.is_empty() {
            continue;
        }
        loaded.extend(open_slab(state, repo_id, &zone, &object_key, Some(wanted)).await?);
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_commit_errors_preserve_staged_slabs() {
        assert!(!is_definitively_rolled_back(PostgresErrorKind::Internal));
        assert!(!is_definitively_rolled_back(PostgresErrorKind::Unavailable));
        assert!(is_definitively_rolled_back(PostgresErrorKind::Conflict));
        assert!(is_definitively_rolled_back(PostgresErrorKind::InvalidInput));
    }
}
