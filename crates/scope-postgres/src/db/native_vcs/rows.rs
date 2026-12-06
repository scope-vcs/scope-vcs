use crate::{
    db::integer_columns::{i64_to_u64, u64_to_i64},
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{ChangeId, FileMode, ObjectId, ZoneEntry};
use sea_orm::QueryResult;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSlabRecord {
    pub zone: ZoneId,
    pub slab_id: String,
    pub object_key: String,
    pub published: bool,
    pub min_seq: u64,
    pub max_seq: u64,
    pub compressed_bytes: u64,
}

pub(super) const SLAB_COLUMNS: &str =
    "zone_id, slab_id, object_key, scope_kind, min_seq, max_seq, compressed_bytes";

impl NativeSlabRecord {
    pub(super) fn from_row(row: &QueryResult) -> Result<Self, PostgresError> {
        Ok(Self {
            zone: zone(row.try_get::<String>("", "zone_id")?)?,
            slab_id: row.try_get("", "slab_id")?,
            object_key: row.try_get("", "object_key")?,
            published: row.try_get::<String>("", "scope_kind")? == PUBLISHED,
            min_seq: seq(row.try_get("", "min_seq")?)?,
            max_seq: seq(row.try_get("", "max_seq")?)?,
            compressed_bytes: i64_to_u64(row.try_get("", "compressed_bytes")?, "slab size")?,
        })
    }
}

pub(super) const PUBLISHED: &str = "published";
pub(super) const DRAFT: &str = "draft";

pub(super) fn zone(raw: String) -> Result<ZoneId, PostgresError> {
    ZoneId::parse(&raw).map_err(PostgresError::from)
}

pub(super) fn zone_ids(zones: &[ZoneId]) -> Vec<String> {
    zones.iter().map(|zone| zone.as_str().to_string()).collect()
}

pub(super) fn object_id(raw: &str) -> Result<ObjectId, PostgresError> {
    ObjectId::from_hex(raw).map_err(PostgresError::internal)
}

pub(super) fn change_id(raw: &str) -> Result<ChangeId, PostgresError> {
    ChangeId::from_hex(raw).map_err(PostgresError::internal)
}

pub(super) fn seq(value: i64) -> Result<u64, PostgresError> {
    i64_to_u64(value, "zone sequence")
}

pub(super) fn seq_column(value: u64) -> Result<i64, PostgresError> {
    u64_to_i64(value, "zone sequence")
}

pub(super) fn mode_text(mode: FileMode) -> String {
    format!("{:o}", mode.bits())
}

pub(super) fn mode(raw: &str) -> Result<FileMode, PostgresError> {
    u32::from_str_radix(raw, 8)
        .ok()
        .and_then(|bits| FileMode::from_bits(bits).ok())
        .ok_or_else(|| PostgresError::internal_message("stored file mode is malformed"))
}

pub(super) fn entry(
    path: ScopePath,
    row: &QueryResult,
    size_column: &str,
) -> Result<ZoneEntry, PostgresError> {
    Ok(ZoneEntry {
        path,
        mode: mode(&row.try_get::<String>("", "mode")?)?,
        object_id: object_id(&row.try_get::<String>("", "object_id")?)?,
        size_bytes: i64_to_u64(row.try_get("", size_column)?, "object size")?,
    })
}
