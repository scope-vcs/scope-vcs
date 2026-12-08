use crate::{
    db::integer_columns::{i64_to_u64, u64_to_i64},
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{ChangeId, FileMode, ObjectId, ZoneEntry};
use sea_orm::{DatabaseBackend, QueryResult, Statement, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSlabRecord {
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub slab_id: String,
    pub object_key: String,
    pub min_seq: u64,
    pub max_seq: u64,
    pub compressed_bytes: u64,
}

pub(super) fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

pub(super) const SLAB_COLUMNS: &str = "repo_id, incarnation_id, zone_id, slab_id, object_key, \
     min_seq, max_seq, compressed_bytes";

impl NativeSlabRecord {
    pub(super) fn from_row(row: &QueryResult) -> Result<Self, PostgresError> {
        Ok(Self {
            repo_id: row.try_get("", "repo_id")?,
            incarnation_id: row.try_get("", "incarnation_id")?,
            zone: zone(row.try_get::<String>("", "zone_id")?)?,
            slab_id: row.try_get("", "slab_id")?,
            object_key: row.try_get("", "object_key")?,
            min_seq: seq(row.try_get("", "min_seq")?)?,
            max_seq: seq(row.try_get("", "max_seq")?)?,
            compressed_bytes: i64_to_u64(row.try_get("", "compressed_bytes")?, "slab size")?,
        })
    }
}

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

pub(super) fn mode_code(mode: FileMode) -> i16 {
    match mode {
        FileMode::Regular => 0,
        FileMode::Executable => 1,
        FileMode::Symlink => 2,
    }
}

pub(super) fn mode(code: i16) -> Result<FileMode, PostgresError> {
    match code {
        0 => Ok(FileMode::Regular),
        1 => Ok(FileMode::Executable),
        2 => Ok(FileMode::Symlink),
        _ => Err(PostgresError::internal_message(
            "stored file mode is malformed",
        )),
    }
}

pub(super) fn path_entry(
    path: ScopePath,
    row: &QueryResult,
) -> Result<Option<ZoneEntry>, PostgresError> {
    if row.try_get::<bool>("", "deleted")? {
        return Ok(None);
    }
    Ok(Some(ZoneEntry {
        path,
        mode: mode(row.try_get::<i16>("", "mode")?)?,
        object_id: object_id(&row.try_get::<String>("", "object_id")?)?,
        size_bytes: i64_to_u64(row.try_get("", "size_bytes")?, "object size")?,
    }))
}
