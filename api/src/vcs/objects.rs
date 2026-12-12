use super::write::ZoneOps;
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_vcs::{DeltaOp, ObjectId, UploadedObject, blob_id};
use std::collections::BTreeMap;

pub(super) const MAX_UPLOAD_BYTES: u64 = 48 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Uploads(BTreeMap<ObjectId, Vec<u8>>);

impl Uploads {
    pub(super) fn verify(uploaded: Vec<UploadedObject>) -> Result<Self, ApiError> {
        let mut by_id = BTreeMap::new();
        let mut total = 0_u64;
        for object in uploaded {
            total = total.saturating_add(object.bytes.len() as u64);
            if total > MAX_UPLOAD_BYTES {
                return Err(ApiError::payload_too_large(format!(
                    "a native push can upload at most {MAX_UPLOAD_BYTES} bytes"
                )));
            }
            if blob_id(&object.bytes) != object.object_id {
                return Err(ApiError::bad_request(format!(
                    "uploaded object {} does not match its content",
                    object.object_id
                )));
            }
            by_id.insert(object.object_id, object.bytes);
        }
        Ok(Self(by_id))
    }

    pub(super) fn get(&self, id: &ObjectId) -> Option<&Vec<u8>> {
        self.0.get(id)
    }

    pub(super) fn blobs(&self) -> &BTreeMap<ObjectId, Vec<u8>> {
        &self.0
    }
}

pub(super) type ZoneObjects = BTreeMap<ZoneId, BTreeMap<ObjectId, Vec<u8>>>;
pub(super) type References = BTreeMap<ZoneId, BTreeMap<ObjectId, u64>>;
pub(super) type StoredSizes = BTreeMap<(ZoneId, ObjectId), u64>;

pub(super) fn referenced(zone_ops: &ZoneOps) -> Result<References, ApiError> {
    let mut declared = BTreeMap::<ObjectId, u64>::new();
    let mut references = References::new();
    for (zone, ops) in zone_ops {
        let ids = references.entry(zone.clone()).or_default();
        for op in ops {
            let DeltaOp::Upsert {
                object_id,
                size_bytes,
                ..
            } = op
            else {
                continue;
            };
            if *declared.entry(*object_id).or_insert(*size_bytes) != *size_bytes {
                return Err(ApiError::bad_request(format!(
                    "object {object_id} is declared with conflicting sizes"
                )));
            }
            ids.insert(*object_id, *size_bytes);
        }
    }
    Ok(references)
}

pub(super) fn is_stored(
    stored: &StoredSizes,
    zone: &ZoneId,
    id: &ObjectId,
    size_bytes: u64,
) -> Result<bool, ApiError> {
    match stored.get(&(zone.clone(), *id)) {
        Some(stored) if *stored != size_bytes => Err(ApiError::bad_request(format!(
            "object {id} is {stored} bytes, not {size_bytes}"
        ))),
        Some(_) => Ok(true),
        None => Ok(false),
    }
}

pub(super) async fn verify_possession(
    state: &AppState,
    (repo_id, request_id): (&str, Option<&str>),
    zone_ops: &ZoneOps,
    uploads: &Uploads,
) -> Result<ZoneObjects, ApiError> {
    let references = referenced(zone_ops)?;
    let declared = references
        .values()
        .flatten()
        .map(|(id, size_bytes)| (*id, *size_bytes))
        .collect::<BTreeMap<_, _>>();
    for (id, bytes) in &uploads.0 {
        match declared.get(id) {
            None => {
                return Err(ApiError::bad_request(format!(
                    "uploaded object {id} is not referenced by this change"
                )));
            }
            Some(size_bytes) if bytes.len() as u64 != *size_bytes => {
                return Err(ApiError::bad_request(format!(
                    "uploaded object {id} is {} bytes, not {size_bytes}",
                    bytes.len()
                )));
            }
            Some(_) => {}
        }
    }
    let zones = references.keys().cloned().collect::<Vec<_>>();
    let ids = declared.into_keys().collect::<Vec<_>>();
    let stored = state
        .metadata
        .native_vcs()
        .published_objects_in(repo_id, &zones, &ids, request_id)
        .await?;
    let mut to_store = ZoneObjects::new();
    let mut expanded_bytes = 0_u64;
    for (zone, ids) in references {
        for (id, size_bytes) in ids {
            if is_stored(&stored, &zone, &id, size_bytes)? {
                continue;
            }
            let bytes = uploads.get(&id).ok_or_else(|| {
                ApiError::bad_request(format!("object {id} must be uploaded with this change"))
            })?;
            expanded_bytes = expanded_bytes.saturating_add(bytes.len() as u64);
            if expanded_bytes > MAX_UPLOAD_BYTES {
                return Err(ApiError::payload_too_large(format!(
                    "a native push can store at most {MAX_UPLOAD_BYTES} bytes across zones"
                )));
            }
            to_store
                .entry(zone.clone())
                .or_default()
                .insert(id, bytes.clone());
        }
    }
    Ok(to_store)
}
