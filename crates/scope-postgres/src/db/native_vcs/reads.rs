use super::rows::{
    NativeSlabRecord, SLAB_COLUMNS, change_id, entry, object_id, seq, seq_column, zone, zone_ids,
};
use crate::{
    db::{NativeVcsStore, integer_columns::i64_to_u64, json::decode_json},
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{ChangeId, DeltaOp, ObjectId, ZoneDelta, ZoneEntry};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeZoneHead {
    pub head_seq: u64,
    pub policy_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeZoneFrontier {
    pub zone: ZoneId,
    pub head_seq: u64,
    pub manifest_id: Option<ObjectId>,
    pub manifest: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativePathState {
    pub last_seq: u64,
    pub entry: Option<ZoneEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeObjectLocation {
    Inline(Vec<u8>),
    Slab { slab_id: String, object_key: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeStoredObject {
    pub zone: ZoneId,
    pub object_id: ObjectId,
    pub size_bytes: u64,
    pub location: NativeObjectLocation,
}

fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn hex_ids(ids: &[ObjectId]) -> Vec<String> {
    ids.iter().map(ObjectId::to_hex).collect()
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_heads"))]
    pub async fn zone_heads(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneHead>, PostgresError> {
        let mut heads = zones
            .iter()
            .map(|zone| (zone.clone(), NativeZoneHead::default()))
            .collect::<BTreeMap<_, _>>();
        for row in self
            .db
            .query_all_raw(statement(
                "SELECT zone_id, head_seq, policy_digest FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?
        {
            heads.insert(
                zone(row.try_get("", "zone_id")?)?,
                NativeZoneHead {
                    head_seq: seq(row.try_get("", "head_seq")?)?,
                    policy_digest: row.try_get("", "policy_digest")?,
                },
            );
        }
        Ok(heads)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_frontiers"))]
    pub async fn zone_frontiers(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        let rows = self
            .db
            .query_all_raw(statement(
                "SELECT zone_id, head_seq, manifest_id, manifest_bytes
                 FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?;
        let mut frontiers = zones
            .iter()
            .map(|zone| {
                let empty = NativeZoneFrontier {
                    zone: zone.clone(),
                    head_seq: 0,
                    manifest_id: None,
                    manifest: None,
                };
                (zone.clone(), empty)
            })
            .collect::<BTreeMap<_, _>>();
        for row in rows {
            let zone = zone(row.try_get("", "zone_id")?)?;
            let manifest_id = row
                .try_get::<Option<String>>("", "manifest_id")?
                .map(|raw| object_id(&raw))
                .transpose()?;
            frontiers.insert(
                zone.clone(),
                NativeZoneFrontier {
                    zone,
                    head_seq: seq(row.try_get("", "head_seq")?)?,
                    manifest_id,
                    manifest: row.try_get("", "manifest_bytes")?,
                },
            );
        }
        Ok(frontiers)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_deltas_after"))]
    pub async fn zone_deltas_after(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        after_seq: u64,
        through_seq: u64,
    ) -> Result<Vec<ZoneDelta>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                        ops_json
                 FROM scope_vcs_delta_log
                 WHERE repo_id = $1 AND zone_id = $2 AND zone_seq > $3
                   AND zone_seq <= $4
                 ORDER BY zone_seq",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(after_seq)?.into(),
                    seq_column(through_seq)?.into(),
                ],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok(ZoneDelta {
                    zone_seq: seq(row.try_get("", "zone_seq")?)?,
                    change_id: change_id(&row.try_get::<String>("", "change_id")?)?,
                    parent_seq: seq(row.try_get("", "parent_seq")?)?,
                    author_id: row.try_get("", "author_id")?,
                    message: row.try_get("", "message")?,
                    occurred_at_unix: row.try_get("", "occurred_at_unix")?,
                    ops: decode_json(row.try_get("", "ops_json")?)?,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_latest_change"))]
    pub async fn latest_change(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<Option<ChangeId>, PostgresError> {
        self.db
            .query_one_raw(statement(
                "SELECT last_change_id FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])
                   AND last_change_id IS NOT NULL
                 ORDER BY last_repo_seq DESC
                 LIMIT 1",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?
            .map(|row| change_id(&row.try_get::<String>("", "last_change_id")?))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_objects"))]
    pub async fn published_objects_in(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        ids: &[ObjectId],
    ) -> Result<BTreeSet<(ZoneId, ObjectId)>, PostgresError> {
        if zones.is_empty() || ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        self.db
            .query_all_raw(statement(
                "SELECT zone_id, object_id FROM scope_vcs_objects
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])
                   AND object_id = ANY($3::text[])",
                vec![repo_id.into(), zone_ids(zones).into(), hex_ids(ids).into()],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    zone(row.try_get("", "zone_id")?)?,
                    object_id(&row.try_get::<String>("", "object_id")?)?,
                ))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_object_reads"))]
    pub async fn published_objects(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        ids: &[ObjectId],
    ) -> Result<Vec<NativeStoredObject>, PostgresError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.db
            .query_all_raw(statement(
                "SELECT object.object_id, object.storage_kind, object.slab_id,
                        object.inline_bytes, object.size_bytes, slab.object_key
                 FROM scope_vcs_objects object
                 LEFT JOIN scope_vcs_slabs slab ON slab.repo_id = object.repo_id
                   AND slab.zone_id = object.zone_id AND slab.slab_id = object.slab_id
                 WHERE object.repo_id = $1 AND object.zone_id = $2
                   AND object.object_id = ANY($3::text[])",
                vec![repo_id.into(), zone.as_str().into(), hex_ids(ids).into()],
            ))
            .await?
            .into_iter()
            .map(|row| {
                let location = match row.try_get::<Option<Vec<u8>>>("", "inline_bytes")? {
                    Some(bytes) => NativeObjectLocation::Inline(bytes),
                    None => NativeObjectLocation::Slab {
                        slab_id: row.try_get("", "slab_id")?,
                        object_key: row.try_get("", "object_key")?,
                    },
                };
                Ok(NativeStoredObject {
                    zone: zone.clone(),
                    object_id: object_id(&row.try_get::<String>("", "object_id")?)?,
                    size_bytes: i64_to_u64(row.try_get("", "size_bytes")?, "object size")?,
                    location,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_slabs"))]
    pub async fn published_slabs(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        slab_ids: Option<&[String]>,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let mut values = vec![repo_id.into(), zone_ids(zones).into()];
        let filter = match slab_ids {
            Some(ids) => {
                values.push(ids.to_vec().into());
                "AND slab_id = ANY($3::text[])"
            }
            None => "",
        };
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs
                     WHERE repo_id = $1 AND zone_id = ANY($2::text[]) {filter}
                     ORDER BY zone_id, min_seq, slab_id"
                ),
                values,
            ))
            .await?
            .iter()
            .map(NativeSlabRecord::from_row)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_slab"))]
    pub async fn slab(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        slab_id: &str,
    ) -> Result<Option<NativeSlabRecord>, PostgresError> {
        self.db
            .query_one_raw(statement(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs
                     WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3"
                ),
                vec![repo_id.into(), zone.as_str().into(), slab_id.into()],
            ))
            .await?
            .as_ref()
            .map(NativeSlabRecord::from_row)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_path_states"))]
    pub async fn path_states(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        paths: &[ScopePath],
    ) -> Result<BTreeMap<ScopePath, NativePathState>, PostgresError> {
        let raw = paths
            .iter()
            .map(|path| path.as_str().to_string())
            .collect::<Vec<_>>();
        let mut states = BTreeMap::new();
        for row in self
            .db
            .query_all_raw(statement(
                "SELECT path, last_seq, mode, object_id, size_bytes, deleted
                 FROM scope_vcs_path_last_seq
                 WHERE repo_id = $1 AND zone_id = $2 AND path = ANY($3::text[])",
                vec![repo_id.into(), zone.as_str().into(), raw.into()],
            ))
            .await?
        {
            let path = ScopePath::parse(&row.try_get::<String>("", "path")?)
                .map_err(PostgresError::internal)?;
            let entry = if row.try_get::<bool>("", "deleted")? {
                None
            } else {
                Some(entry(path.clone(), &row, "size_bytes")?)
            };
            let last_seq = seq(row.try_get("", "last_seq")?)?;
            states.insert(path, NativePathState { last_seq, entry });
        }
        Ok(states)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_path_version_at"))]
    pub async fn path_version_at(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        path: &ScopePath,
        at_seq: u64,
    ) -> Result<Option<ZoneEntry>, PostgresError> {
        let probe = serde_json::json!([{ "path": path.as_str() }]);
        let Some(row) = self
            .db
            .query_one_raw(statement(
                "SELECT ops_json FROM scope_vcs_delta_log
                 WHERE repo_id = $1 AND zone_id = $2 AND zone_seq <= $3 AND ops_json @> $4
                 ORDER BY zone_seq DESC LIMIT 1",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(at_seq)?.into(),
                    probe.into(),
                ],
            ))
            .await?
        else {
            return Ok(None);
        };
        let ops: Vec<DeltaOp> = decode_json(row.try_get("", "ops_json")?)?;
        Ok(ops
            .into_iter()
            .find(|op| op.path() == path)
            .and_then(|op| match op {
                DeltaOp::Upsert {
                    path,
                    mode,
                    object_id,
                    size_bytes,
                } => Some(ZoneEntry {
                    path,
                    mode,
                    object_id,
                    size_bytes,
                }),
                DeltaOp::Delete { .. } => None,
            }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_policy_candidates"))]
    pub async fn zone_policy_candidates(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        own_rules: &[String],
        foreign_rules: &[String],
        include_unmatched: bool,
    ) -> Result<Vec<ScopePath>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT path FROM scope_vcs_path_last_seq
                 WHERE repo_id = $1 AND zone_id = $2 AND (
                   (($5 OR cardinality($4::text[]) > 0) AND octet_length(path) <> char_length(path))
                   OR EXISTS (
                     SELECT 1 FROM unnest($4::text[]) AS rule(base)
                     WHERE octet_length(rule.base) <> char_length(rule.base)
                   )
                   OR ($5 AND NOT EXISTS (
                     SELECT 1 FROM unnest($3::text[]) AS rule(base)
                     WHERE lower(path) = lower(rule.base)
                        OR starts_with(lower(path), lower(rule.base) || '/')
                   ))
                   OR EXISTS (
                     SELECT 1 FROM unnest($4::text[]) AS rule(base)
                     WHERE lower(path) = lower(rule.base)
                        OR starts_with(lower(path), lower(rule.base) || '/')
                   )
                 )",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    own_rules.to_vec().into(),
                    foreign_rules.to_vec().into(),
                    include_unmatched.into(),
                ],
            ))
            .await?
            .into_iter()
            .map(|row| {
                ScopePath::parse(row.try_get::<String>("", "path")?)
                    .map_err(PostgresError::internal)
            })
            .collect()
    }
}
