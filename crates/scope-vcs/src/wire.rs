use crate::{
    delta::{DeltaOp, ZoneDelta},
    id::{ChangeId, ObjectId},
};
use scope_domain::views::{ViewId, ZoneId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAIN_REF: &str = "main";
pub const INLINE_UPLOAD_LIMIT_BYTES: u64 = 262_144;
pub const NATIVE_PROTOCOL_VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub ref_name: String,
    #[serde(default)]
    pub include_history: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_manifest_entries: Option<u32>,
}

impl OpenRequest {
    pub fn head(include_history: bool) -> Self {
        Self {
            ref_name: MAIN_REF.to_string(),
            include_history,
            manifest_cursor: None,
            max_manifest_entries: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneFrontierSummary {
    pub zone: ZoneId,
    pub head_seq: u64,
    pub manifest_id: Option<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedSlabDescriptor {
    pub zone: ZoneId,
    pub slab_id: String,
    pub min_seq: u64,
    pub max_seq: u64,
    pub compressed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenResponse {
    pub protocol_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<String>,
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation_id: Option<String>,
    pub view: ViewId,
    pub change_id: Option<ChangeId>,
    pub zones: Vec<ZoneFrontierSummary>,
    #[serde(with = "base64_map")]
    pub inline_manifests: BTreeMap<ZoneId, Vec<u8>>,
    pub published_slabs: Vec<PublishedSlabDescriptor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub manifest_chunks: Vec<ManifestChunkPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_manifest_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestChunkPage {
    pub zone: ZoneId,
    pub index: u32,
    #[serde(with = "base64_bytes")]
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCheckout {
    pub incarnation_id: String,
    pub policy_digest: String,
    pub frontier: BTreeMap<ZoneId, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<SyncCheckout>,
    pub ref_name: String,
    #[serde(default)]
    pub frontier: BTreeMap<ZoneId, u64>,
    #[serde(default)]
    pub include_objects: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireObject {
    pub zone: ZoneId,
    pub id: ObjectId,
    #[serde(with = "base64_bytes")]
    pub bytes: Vec<u8>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncResponse {
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation_id: Option<String>,
    pub change_id: Option<ChangeId>,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub deltas: BTreeMap<ZoneId, Vec<ZoneDelta>>,
    pub objects: Vec<WireObject>,
    pub published_slabs: Vec<PublishedSlabDescriptor>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRequest {
    #[serde(default)]
    pub expected_zone_seqs: BTreeMap<ZoneId, u64>,
    pub ops: Vec<DeltaOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_incarnation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareResponse {
    pub ticket_id: String,
    pub missing_object_ids: Vec<ObjectId>,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadedObject {
    pub object_id: ObjectId,
    #[serde(with = "base64_bytes")]
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRequest {
    pub ticket_id: String,
    pub message: String,
    pub ops: Vec<DeltaOp>,
    #[serde(default)]
    pub uploaded_objects: Vec<UploadedObject>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedZone {
    pub parent_seq: u64,
    pub zone_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyResponse {
    pub change_id: ChangeId,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub committed_zones: BTreeMap<ZoneId, CommittedZone>,
    pub merged_paths: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub policy_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeRequestRevisionRequest {
    #[serde(default)]
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub ops: Vec<DeltaOp>,
    #[serde(default)]
    pub uploaded_objects: Vec<UploadedObject>,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_incarnation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_base_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_head_oid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeRequestRevisionResponse {
    pub request_id: String,
    pub revision_id: String,
    pub head_oid: String,
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub changed_files: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectsRequest {
    pub object_ids: Vec<ObjectId>,
}

mod base64_bytes {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        STANDARD.decode(encoded).map_err(D::Error::custom)
    }
}

mod base64_map {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use scope_domain::views::ZoneId;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::SerializeMap as _};
    use std::collections::BTreeMap;

    pub(super) fn serialize<S: Serializer>(
        values: &BTreeMap<ZoneId, Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(values.len()))?;
        for (zone, bytes) in values {
            map.serialize_entry(zone, &STANDARD.encode(bytes))?;
        }
        map.end()
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<ZoneId, Vec<u8>>, D::Error> {
        BTreeMap::<ZoneId, String>::deserialize(deserializer)?
            .into_iter()
            .map(|(zone, encoded)| {
                STANDARD
                    .decode(encoded)
                    .map(|bytes| (zone, bytes))
                    .map_err(D::Error::custom)
            })
            .collect()
    }
}
