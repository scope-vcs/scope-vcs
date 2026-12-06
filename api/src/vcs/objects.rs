use super::paths::ZoneOps;
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_vcs::{DeltaOp, ObjectId, UploadedObject, chunking::blob_id};
use std::collections::{BTreeMap, BTreeSet};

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
}

pub(super) type ZoneObjects = BTreeMap<ZoneId, BTreeMap<ObjectId, Vec<u8>>>;

pub(super) fn referenced(zone_ops: &ZoneOps) -> BTreeMap<ZoneId, BTreeMap<ObjectId, u64>> {
    zone_ops
        .iter()
        .map(|(zone, ops)| {
            let ids = ops
                .iter()
                .filter_map(|op| match op {
                    DeltaOp::Upsert {
                        object_id,
                        size_bytes,
                        ..
                    } => Some((*object_id, *size_bytes)),
                    DeltaOp::Delete { .. } => None,
                })
                .collect();
            (zone.clone(), ids)
        })
        .collect()
}

pub(super) async fn verify_possession(
    state: &AppState,
    repo_id: &str,
    zone_ops: &ZoneOps,
    uploads: &Uploads,
) -> Result<ZoneObjects, ApiError> {
    let references = referenced(zone_ops);
    let mut all_ids = BTreeSet::new();
    for ids in references.values() {
        for (id, size_bytes) in ids {
            if let Some(bytes) = uploads.get(id)
                && bytes.len() as u64 != *size_bytes
            {
                return Err(ApiError::bad_request(format!(
                    "uploaded object {id} is {} bytes, not {size_bytes}",
                    bytes.len()
                )));
            }
            all_ids.insert(*id);
        }
    }
    if let Some(unused) = uploads.0.keys().find(|id| !all_ids.contains(*id)) {
        return Err(ApiError::bad_request(format!(
            "uploaded object {unused} is not referenced by this change"
        )));
    }
    let zones = references.keys().cloned().collect::<Vec<_>>();
    let ids = all_ids.into_iter().collect::<Vec<_>>();
    let present = state
        .metadata
        .native_vcs()
        .published_objects_in(repo_id, &zones, &ids)
        .await?;
    let mut to_store = ZoneObjects::new();
    for (zone, ids) in references {
        for id in ids.into_keys() {
            if present.contains(&(zone.clone(), id)) {
                continue;
            }
            let bytes = uploads.get(&id).ok_or_else(|| {
                ApiError::bad_request(format!("object {id} must be uploaded with this change"))
            })?;
            to_store
                .entry(zone.clone())
                .or_default()
                .insert(id, bytes.clone());
        }
    }
    Ok(to_store)
}
