pub(super) use super::slab_reads::{SlabReadMode, open_slab};
use super::{access::NativeRepo, objects::ZoneObjects};
use crate::{error::ApiError, state::AppState};
use axum::body::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use scope_domain::views::ZoneId;
use scope_postgres::{
    db::{
        NativeObjectLocation, NativeObjectPayload, NativeObjectWrite, NativePendingSlab,
        NativeSlabObjectHint, NativeSlabObjectWrite, NativeSlabWrite, NativeStoredObject,
    },
    error::{PostgresError, PostgresErrorKind},
};
use scope_storage::BackendErrorKind;
pub(super) use scope_vcs::Incarnation;
use scope_vcs::{
    INLINE_UPLOAD_LIMIT_BYTES, MasterKeyRing, ObjectId, SealedSlab, SlabWriter, VcsError, ZoneKek,
    blob_id, derive_zone_kek, inline_key_version, open_inline_object, seal_inline_object,
    slab_storage_key,
};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    time::Instant,
};

#[derive(Default)]
pub(super) struct StagedObjects {
    pub(super) slabs: Vec<NativeSlabWrite>,
    pub(super) objects: Vec<NativeObjectWrite>,
}

pub(super) fn vcs_error(error: VcsError) -> ApiError {
    ApiError::internal_message(format!("native VCS storage failed: {error}"))
}

pub(super) fn backend_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::infrastructure_unavailable(format!("native VCS object storage failed: {error}"))
}

impl NativeRepo {
    pub(super) fn incarnation(&self) -> Incarnation<'_> {
        Incarnation {
            repo_id: &self.repo_id,
            incarnation_id: &self.incarnation_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SlabRef {
    pub(crate) zone: ZoneId,
    pub(crate) slab_id: String,
    pub(crate) object_key: String,
    pub(crate) compressed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WantedSlabObject {
    pub(super) object_id: ObjectId,
    pub(super) size_bytes: u64,
    pub(super) direct: Option<NativeSlabObjectHint>,
}

impl WantedSlabObject {
    pub(super) fn plain(object_id: ObjectId) -> Self {
        Self {
            object_id,
            size_bytes: 0,
            direct: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Located {
    pub(super) inline: BTreeMap<ObjectId, Vec<u8>>,
    pub(super) slabs: BTreeMap<SlabRef, Vec<WantedSlabObject>>,
}

impl Located {
    fn add_slab(&mut self, object: NativeStoredObject) -> Option<NativeStoredObject> {
        let NativeObjectLocation::Slab {
            slab_id,
            object_key,
            compressed_bytes,
            direct,
        } = object.location
        else {
            return Some(object);
        };
        let slab = SlabRef {
            zone: object.zone,
            slab_id,
            object_key,
            compressed_bytes,
        };
        self.slabs.entry(slab).or_default().push(WantedSlabObject {
            object_id: object.object_id,
            size_bytes: object.size_bytes,
            direct: direct.map(|hint| *hint),
        });
        None
    }
}

fn seal_inline(
    kek: &ZoneKek,
    repo: Incarnation<'_>,
    id: &ObjectId,
    bytes: &[u8],
) -> Result<Vec<u8>, ApiError> {
    seal_inline_object(kek, repo, id, bytes).map_err(vcs_error)
}

pub(super) fn open_inline(
    kek: &ZoneKek,
    repo: Incarnation<'_>,
    id: &ObjectId,
    sealed: &[u8],
) -> Result<Vec<u8>, ApiError> {
    let payload = open_inline_object(kek, repo, id, sealed).map_err(vcs_error)?;
    if blob_id(&payload) != *id {
        return Err(vcs_error(VcsError::Integrity("inline blob")));
    }
    Ok(payload)
}

pub(super) fn zone_kek(
    state: &AppState,
    repo: Incarnation<'_>,
    zone: &ZoneId,
) -> Result<ZoneKek, ApiError> {
    let version = if state.native_rollout.allows(repo.repo_id) {
        state.vcs_master_keys.active().key_version()
    } else {
        1
    };
    reader_kek(&state.vcs_master_keys, repo, zone, version)
}

pub(super) fn reader_kek(
    keys: &MasterKeyRing,
    repo: Incarnation<'_>,
    zone: &ZoneId,
    version: u32,
) -> Result<ZoneKek, ApiError> {
    let key = keys.get(version).ok_or_else(|| {
        ApiError::internal_message(format!("native VCS key version {version} is unavailable"))
    })?;
    Ok(derive_zone_kek(
        key,
        repo.repo_id,
        repo.incarnation_id,
        zone,
    ))
}

pub(super) fn open_inline_batch(
    keys: &MasterKeyRing,
    repo: Incarnation<'_>,
    items: impl IntoIterator<Item = (ZoneId, ObjectId, Vec<u8>)>,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let mut opened = BTreeMap::new();
    let mut keks = BTreeMap::new();
    for (zone, id, sealed) in items {
        let version = inline_key_version(&sealed).map_err(vcs_error)?;
        let kek = match keks.entry((zone, version)) {
            Entry::Vacant(entry) => {
                let kek = reader_kek(keys, repo, &entry.key().0, version)?;
                entry.insert(kek)
            }
            Entry::Occupied(entry) => entry.into_mut(),
        };
        opened.insert(id, open_inline(kek, repo, &id, &sealed)?);
    }
    Ok(opened)
}

pub(super) async fn stage(
    state: &AppState,
    repo: Incarnation<'_>,
    blobs: ZoneObjects,
) -> Result<StagedObjects, ApiError> {
    let total = blobs
        .values()
        .flat_map(BTreeMap::values)
        .map(|bytes| bytes.len() as u64)
        .sum::<u64>();
    if total <= INLINE_UPLOAD_LIMIT_BYTES {
        let mut objects = Vec::new();
        for (zone, blobs) in blobs {
            let kek = zone_kek(state, repo, &zone)?;
            for (object_id, bytes) in blobs {
                objects.push(NativeObjectWrite {
                    zone: zone.clone(),
                    object_id,
                    size_bytes: bytes.len() as u64,
                    payload: NativeObjectPayload::Inline(seal_inline(
                        &kek, repo, &object_id, &bytes,
                    )?),
                });
            }
        }
        return Ok(StagedObjects {
            slabs: Vec::new(),
            objects,
        });
    }
    let mut staged = StagedObjects::default();
    if let Err(error) = stage_slabs(state, repo, blobs, &mut staged).await {
        discard(state, &staged.slabs).await;
        return Err(error);
    }
    Ok(staged)
}

async fn stage_slabs(
    state: &AppState,
    repo: Incarnation<'_>,
    blobs: ZoneObjects,
    staged: &mut StagedObjects,
) -> Result<(), ApiError> {
    for (zone, objects) in blobs {
        let kek = zone_kek(state, repo, &zone)?;
        let sizes = objects
            .iter()
            .map(|(id, bytes)| (*id, bytes.len() as u64))
            .collect::<BTreeMap<_, _>>();
        let sealed = blocking("slab task failed", move || seal_slabs(&kek, objects))
            .await?
            .map_err(vcs_error)?;
        for mut slab in sealed {
            let locations = std::mem::take(&mut slab.locations);
            let write = upload_slab(state, repo, &zone, slab).await?;
            staged
                .objects
                .extend(locations.into_iter().map(|(object_id, location)| {
                    NativeObjectWrite {
                        zone: zone.clone(),
                        object_id,
                        size_bytes: sizes
                            .get(&object_id)
                            .copied()
                            .unwrap_or(u64::from(location.length)),
                        payload: NativeObjectPayload::Slab(NativeSlabObjectWrite {
                            slab_id: write.slab_id.clone(),
                            frame_index: location.frame_index,
                            offset_in_frame: location.offset_in_frame,
                        }),
                    }
                }));
            staged.slabs.push(write);
        }
    }
    Ok(())
}

pub(super) async fn upload_slab(
    state: &AppState,
    repo: Incarnation<'_>,
    zone: &ZoneId,
    slab: SealedSlab,
) -> Result<NativeSlabWrite, ApiError> {
    let slab_id = hex::encode(slab.slab_id);
    let object_key = slab_storage_key(repo.repo_id, repo.incarnation_id, zone, &slab_id);
    let compressed_bytes = slab.bytes.len() as u64;
    state
        .metadata
        .native_vcs()
        .record_pending_slab(&NativePendingSlab {
            repo_id: repo.repo_id.to_string(),
            incarnation_id: repo.incarnation_id.to_string(),
            zone: zone.clone(),
            slab_id: slab_id.clone(),
            object_key: object_key.clone(),
        })
        .await?;
    let started = Instant::now();
    let result = state
        .object_backend
        .put(&object_key, Bytes::from(slab.bytes))
        .await;
    record_slab_io("native_put", started, compressed_bytes, result.is_ok());
    if let Err(error) = result {
        delete_slab(state, &object_key).await;
        return Err(backend_error(error));
    }
    Ok(NativeSlabWrite {
        zone: zone.clone(),
        slab_id,
        object_key,
        key_version: slab.key_version,
        compressed_bytes,
        wrapped_key: slab.wrapped_key,
        frame_table: slab.frame_table,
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
    if let Err(error) = delete_stored_slab(state, object_key).await {
        tracing::warn!(
            ?error,
            object_key,
            "failed to delete an uncommitted native VCS slab"
        );
        return;
    }
    if let Err(error) = state
        .metadata
        .native_vcs()
        .delete_pending_slab(object_key)
        .await
    {
        tracing::warn!(%error, object_key, "failed to release a pending native VCS slab");
    }
}

pub(super) async fn delete_stored_slab(state: &AppState, object_key: &str) -> Result<(), ApiError> {
    let started = Instant::now();
    let result = state.object_backend.delete(object_key).await;
    record_slab_io("native_delete", started, 0, result.is_ok());
    match result {
        Err(error) if error.kind() != BackendErrorKind::NotFound => Err(backend_error(error)),
        _ => Ok(()),
    }
}

pub(super) fn seal_slabs(
    kek: &ZoneKek,
    objects: BTreeMap<ObjectId, Vec<u8>>,
) -> Result<Vec<SealedSlab>, VcsError> {
    let mut sealed = Vec::new();
    let mut writer = SlabWriter::new(kek)?;
    for (id, bytes) in objects {
        if writer.should_seal() {
            let full = std::mem::replace(&mut writer, SlabWriter::new(kek)?);
            sealed.push(full.seal()?);
        }
        writer.append(id, &bytes)?;
    }
    sealed.push(writer.seal()?);
    Ok(sealed)
}

pub(super) async fn locate(
    state: &AppState,
    repo: Incarnation<'_>,
    stored: Vec<NativeStoredObject>,
    published_only: bool,
) -> Result<Located, ApiError> {
    let repo_id = repo.repo_id;
    let mut located = Located::default();
    let mut inline = Vec::new();
    for object in stored {
        if let Some(object) = located.add_slab(object) {
            inline.push((object.zone, object.object_id));
        }
    }
    let store = state.metadata.native_vcs();
    let mut bytes = store.inline_object_bytes(repo_id, &inline).await?;
    let mut moved = BTreeMap::<ZoneId, Vec<ObjectId>>::new();
    let mut sealed_items = Vec::new();
    let mut sealed_bytes = 0_usize;
    for (zone, id) in inline {
        let Some(sealed) = bytes.remove(&(zone.clone(), id)) else {
            moved.entry(zone).or_default().push(id);
            continue;
        };
        sealed_bytes = sealed_bytes.saturating_add(sealed.len());
        sealed_items.push((zone, id, sealed));
    }
    located.inline = if sealed_bytes > 256 * 1024 {
        let owned_repo_id = repo.repo_id.to_string();
        let owned_incarnation_id = repo.incarnation_id.to_string();
        let keys = state.vcs_master_keys.clone();
        blocking("inline decrypt task failed", move || {
            let repo = Incarnation {
                repo_id: &owned_repo_id,
                incarnation_id: &owned_incarnation_id,
            };
            open_inline_batch(&keys, repo, sealed_items)
        })
        .await??
    } else {
        open_inline_batch(&state.vcs_master_keys, repo, sealed_items)?
    };
    for (zone, ids) in moved {
        for object in store
            .stored_objects(repo_id, std::slice::from_ref(&zone), &ids, published_only)
            .await?
        {
            if located.add_slab(object).is_some() {
                return Err(ApiError::internal_message(
                    "a native object changed storage during the read",
                ));
            }
        }
    }
    Ok(located)
}

pub(super) async fn load_blobs(
    state: &AppState,
    repo: &NativeRepo,
    ids: BTreeSet<ObjectId>,
    uploaded: &BTreeMap<ObjectId, Vec<u8>>,
    max_bytes: u64,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let (known, stored): (Vec<_>, Vec<_>) =
        ids.into_iter().partition(|id| uploaded.contains_key(id));
    let mut blobs = known
        .into_iter()
        .map(|id| (id, uploaded[&id].clone()))
        .collect::<BTreeMap<_, _>>();
    let uploaded_bytes = blobs.values().map(|bytes| bytes.len() as u64).sum::<u64>();
    let budget = max_bytes
        .checked_sub(uploaded_bytes)
        .ok_or_else(|| too_large(max_bytes))?;
    if !stored.is_empty() {
        blobs.extend(load_objects(state, repo, &stored, budget, false).await?);
    }
    Ok(blobs)
}

fn too_large(max_bytes: u64) -> ApiError {
    ApiError::payload_too_large(format!(
        "a native object fetch can return at most {max_bytes} bytes; request fewer objects"
    ))
}

pub(super) async fn load_objects(
    state: &AppState,
    repo: &NativeRepo,
    ids: &[ObjectId],
    max_bytes: u64,
    published_only: bool,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let source = (repo.incarnation(), repo.zones.as_slice());
    load_zone_objects(state, source, ids, max_bytes, published_only).await
}

pub(super) async fn load_web_objects(
    state: &AppState,
    repo: &NativeRepo,
    ids: &[ObjectId],
    max_bytes: u64,
    published_only: bool,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let source = (repo.incarnation(), repo.zones.as_slice());
    load_zone_objects_with_mode(
        state,
        source,
        ids,
        max_bytes,
        published_only,
        SlabReadMode::WebFile,
    )
    .await
}

pub(super) async fn load_zone_objects(
    state: &AppState,
    source: (Incarnation<'_>, &[ZoneId]),
    ids: &[ObjectId],
    max_bytes: u64,
    published_only: bool,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    load_zone_objects_with_mode(
        state,
        source,
        ids,
        max_bytes,
        published_only,
        SlabReadMode::Standard,
    )
    .await
}

async fn load_zone_objects_with_mode(
    state: &AppState,
    (repo, zones): (Incarnation<'_>, &[ZoneId]),
    ids: &[ObjectId],
    max_bytes: u64,
    published_only: bool,
    read_mode: SlabReadMode,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let stored = state
        .metadata
        .native_vcs()
        .stored_objects(repo.repo_id, zones, ids, published_only)
        .await?;
    let mut chosen = BTreeMap::new();
    for object in stored {
        let inline = object.location == NativeObjectLocation::Inline;
        match chosen.entry(object.object_id) {
            Entry::Vacant(entry) => {
                entry.insert(object);
            }
            Entry::Occupied(mut entry) if inline => {
                entry.insert(object);
            }
            Entry::Occupied(_) => {}
        }
    }
    let total = chosen
        .values()
        .map(|object: &NativeStoredObject| object.size_bytes)
        .fold(0_u64, u64::saturating_add);
    if total > max_bytes {
        return Err(too_large(max_bytes));
    }
    let located = locate(state, repo, chosen.into_values().collect(), published_only).await?;
    let mut loaded = located.inline;
    let mut reads = stream::iter(located.slabs)
        .map(|(slab, wanted)| async move { open_slab(state, repo, &slab, wanted, read_mode).await })
        .buffer_unordered(4);
    while let Some(objects) = reads.try_next().await? {
        loaded.extend(objects);
    }
    Ok(loaded)
}

fn record_slab_io(operation: &str, started: Instant, bytes: u64, success: bool) {
    tracing::info!(
        operation,
        bytes,
        elapsed_us = started.elapsed().as_micros(),
        success,
        "object store operation timing"
    );
}

pub(super) async fn blocking<T: Send + 'static>(
    failed: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| ApiError::internal_message(format!("{failed}: {error}")))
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
