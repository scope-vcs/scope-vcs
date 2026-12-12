use crate::db::{integer_columns::IntColExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{ChangeId, FileMode, ObjectId, ZoneEntry};
use sea_orm::QueryResult;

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

pub(super) const SLAB_COLUMNS: &str = "repo_id, incarnation_id, zone_id, slab_id, object_key, \
     min_seq, max_seq, compressed_bytes";

impl NativeSlabRecord {
    pub(super) fn from_row(row: &QueryResult) -> Result<Self, PostgresError> {
        Ok(Self {
            repo_id: row.col("repo_id")?,
            incarnation_id: row.col("incarnation_id")?,
            zone: row.zone("zone_id")?,
            slab_id: row.col("slab_id")?,
            object_key: row.col("object_key")?,
            min_seq: row.seq("min_seq")?,
            max_seq: row.seq("max_seq")?,
            compressed_bytes: row.u64("compressed_bytes", "slab size")?,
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
    value.to_u64("zone sequence")
}

pub(super) trait NativeRowExt {
    fn zone(&self, column: &str) -> Result<ZoneId, PostgresError>;
    fn seq(&self, column: &str) -> Result<u64, PostgresError>;
    fn oid(&self, column: &str) -> Result<ObjectId, PostgresError>;
}

impl NativeRowExt for QueryResult {
    fn zone(&self, column: &str) -> Result<ZoneId, PostgresError> {
        zone(self.col(column)?)
    }

    fn seq(&self, column: &str) -> Result<u64, PostgresError> {
        seq(self.col(column)?)
    }

    fn oid(&self, column: &str) -> Result<ObjectId, PostgresError> {
        object_id(&self.col::<String>(column)?)
    }
}

pub(super) fn seq_column(value: u64) -> Result<i64, PostgresError> {
    value.to_i64("zone sequence")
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
    if row.col::<bool>("deleted")? {
        return Ok(None);
    }
    Ok(Some(ZoneEntry {
        path,
        mode: mode(row.col::<i16>("mode")?)?,
        object_id: row.oid("object_id")?,
        size_bytes: row.u64("size_bytes", "object size")?,
    }))
}
