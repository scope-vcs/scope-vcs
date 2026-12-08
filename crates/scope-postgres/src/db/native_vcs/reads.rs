use super::{
    manifests::assembled_manifest,
    retention,
    rows::{
        NativeSlabRecord, SLAB_COLUMNS, change_id, object_id, seq, seq_column, statement, zone,
        zone_ids,
    },
};
use crate::{
    db::{
        NativeVcsStore, begin_metadata_read_snapshot, integer_columns::i64_to_u64,
        json::decode_json,
    },
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{ChangeId, ObjectId, ZoneDelta, ZoneEntry};
use sea_orm::ConnectionTrait;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeZoneHead {
    pub head_seq: u64,
    pub history_floor_seq: u64,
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
    Inline,
    Slab { slab_id: String, object_key: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeStoredObject {
    pub zone: ZoneId,
    pub object_id: ObjectId,
    pub size_bytes: u64,
    pub location: NativeObjectLocation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativePolicyRules {
    pub exact_own: Vec<String>,
    pub recursive_own: Vec<String>,
    pub foreign: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeDeltaPageLimit {
    pub max_deltas: usize,
    pub max_ops: usize,
    pub max_bytes: usize,
    pub allow_first_oversized: bool,
}

impl Default for NativeDeltaPageLimit {
    fn default() -> Self {
        Self {
            max_deltas: usize::MAX,
            max_ops: usize::MAX,
            max_bytes: usize::MAX,
            allow_first_oversized: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeDeltaPage {
    pub history_floor_seq: u64,
    pub deltas: Vec<ZoneDelta>,
    pub ops: usize,
    pub bytes: usize,
}

fn sql_limit(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(super) const PUBLISHED: &str = "EXISTS (
    SELECT 1 FROM scope_vcs_path_versions version
    WHERE version.repo_id = object.repo_id AND version.zone_id = object.zone_id
      AND version.object_id = object.object_id
)";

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
                "SELECT zone_id, head_seq, history_floor_seq, policy_digest
                 FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?
        {
            heads.insert(
                zone(row.try_get("", "zone_id")?)?,
                NativeZoneHead {
                    head_seq: seq(row.try_get("", "head_seq")?)?,
                    history_floor_seq: seq(row.try_get("", "history_floor_seq")?)?,
                    policy_digest: row.try_get("", "policy_digest")?,
                },
            );
        }
        Ok(heads)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_all_zone_heads"))]
    pub async fn all_zone_heads(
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
                "SELECT zone_id, head_seq, history_floor_seq, policy_digest
                 FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1",
                vec![repo_id.into()],
            ))
            .await?
        {
            heads.insert(
                zone(row.try_get("", "zone_id")?)?,
                NativeZoneHead {
                    head_seq: seq(row.try_get("", "head_seq")?)?,
                    history_floor_seq: seq(row.try_get("", "history_floor_seq")?)?,
                    policy_digest: row.try_get("", "policy_digest")?,
                },
            );
        }
        Ok(heads)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_all_zone_frontiers"))]
    pub async fn all_zone_frontiers(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        self.frontier_snapshot(repo_id, zones, None).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_frontiers"))]
    pub async fn zone_frontiers(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        self.frontier_snapshot(repo_id, zones, Some(zones)).await
    }

    async fn frontier_snapshot(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        only: Option<&[ZoneId]>,
    ) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let rows = tx
            .query_all_raw(statement(
                "SELECT frontier.zone_id, frontier.head_seq, manifest.manifest_id,
                        manifest.manifest_bytes, manifest.layout
                 FROM scope_vcs_zone_frontiers frontier
                 LEFT JOIN scope_vcs_zone_manifests manifest
                   ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
                 WHERE frontier.repo_id = $1
                   AND ($2::text[] IS NULL OR frontier.zone_id = ANY($2::text[]))",
                vec![repo_id.into(), only.map(zone_ids).into()],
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
            let (manifest_id, manifest) =
                if row.try_get::<Option<String>>("", "layout")?.as_deref() == Some("chunked") {
                    let (id, bytes) = assembled_manifest(&tx, repo_id, &zone).await?;
                    (Some(id), Some(bytes))
                } else {
                    (
                        row.try_get::<Option<String>>("", "manifest_id")?
                            .map(|raw| object_id(&raw))
                            .transpose()?,
                        row.try_get("", "manifest_bytes")?,
                    )
                };
            frontiers.insert(
                zone.clone(),
                NativeZoneFrontier {
                    zone,
                    head_seq: seq(row.try_get("", "head_seq")?)?,
                    manifest_id,
                    manifest,
                },
            );
        }
        tx.commit().await?;
        Ok(frontiers)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_deltas_after"))]
    pub async fn zone_deltas_after(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        after_seq: u64,
        through_seq: u64,
        limit: NativeDeltaPageLimit,
    ) -> Result<NativeDeltaPage, PostgresError> {
        if after_seq >= through_seq || limit.max_deltas == 0 {
            return Ok(NativeDeltaPage::default());
        }
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let history_floor_seq = tx
            .query_one_raw(statement(
                "SELECT history_floor_seq FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = $2",
                vec![repo_id.into(), zone.as_str().into()],
            ))
            .await?
            .map_or(Ok(0), |row| seq(row.try_get("", "history_floor_seq")?))?;
        let rows = tx
            .query_all_raw(statement(
                "WITH candidate AS (
                   SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                          ops_json,
                          jsonb_array_length(ops_json)::BIGINT AS op_count,
                          (octet_length(ops_json::text) + octet_length(message) + 256)::BIGINT AS row_bytes
                   FROM scope_vcs_delta_log
                   WHERE repo_id = $1 AND zone_id = $2 AND zone_seq > $3
                     AND zone_seq <= $4
                   ORDER BY zone_seq
                   LIMIT $5
                 ),
                 windowed AS (
                   SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                          ops_json, op_count, row_bytes,
                          ROW_NUMBER() OVER (ORDER BY zone_seq) AS row_num,
                          SUM(op_count) OVER (ORDER BY zone_seq) AS cum_ops,
                          SUM(row_bytes) OVER (ORDER BY zone_seq) AS cum_bytes
                   FROM candidate
                 )
                 SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                        ops_json, op_count, row_bytes
                 FROM windowed
                 WHERE (row_num = 1 AND $8) OR (cum_ops <= $6 AND cum_bytes <= $7)
                 ORDER BY zone_seq",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(after_seq)?.into(),
                    seq_column(through_seq)?.into(),
                    sql_limit(limit.max_deltas).into(),
                    sql_limit(limit.max_ops).into(),
                    sql_limit(limit.max_bytes).into(),
                    limit.allow_first_oversized.into(),
                ],
            ))
            .await?;
        tx.commit().await?;
        let mut page = NativeDeltaPage {
            history_floor_seq,
            deltas: Vec::with_capacity(rows.len()),
            ops: 0,
            bytes: 0,
        };
        for row in rows {
            let op_count =
                usize::try_from(row.try_get::<i64>("", "op_count")?.max(0)).unwrap_or(usize::MAX);
            let row_bytes =
                usize::try_from(row.try_get::<i64>("", "row_bytes")?.max(0)).unwrap_or(usize::MAX);
            page.ops = page.ops.saturating_add(op_count);
            page.bytes = page.bytes.saturating_add(row_bytes);
            page.deltas.push(ZoneDelta {
                zone_seq: seq(row.try_get("", "zone_seq")?)?,
                change_id: change_id(&row.try_get::<String>("", "change_id")?)?,
                parent_seq: seq(row.try_get("", "parent_seq")?)?,
                author_id: row.try_get("", "author_id")?,
                message: row.try_get("", "message")?,
                occurred_at_unix: row.try_get("", "occurred_at_unix")?,
                ops: decode_json(row.try_get("", "ops_json")?)?,
            });
        }
        Ok(page)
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
        request_id: Option<&str>,
    ) -> Result<BTreeMap<(ZoneId, ObjectId), u64>, PostgresError> {
        if zones.is_empty() || ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT object.zone_id, object.object_id, object.size_bytes
                     FROM scope_vcs_objects object
                     WHERE object.repo_id = $1 AND object.zone_id = ANY($2::text[])
                       AND object.object_id = ANY($3::text[])
                       AND ({PUBLISHED} OR EXISTS (
                         SELECT 1 FROM scope_vcs_request_objects requested
                         JOIN scope_vcs_request_revisions revision
                           ON revision.revision_id = requested.revision_id
                         WHERE requested.repo_id = object.repo_id
                           AND requested.zone_id = object.zone_id
                           AND requested.object_id = object.object_id
                           AND revision.request_id = $4
                       ))"
                ),
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    hex_ids(ids).into(),
                    request_id.map(str::to_string).into(),
                ],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    (
                        zone(row.try_get("", "zone_id")?)?,
                        object_id(&row.try_get::<String>("", "object_id")?)?,
                    ),
                    i64_to_u64(row.try_get("", "size_bytes")?, "object size")?,
                ))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_object_reads"))]
    pub async fn published_objects(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        ids: &[ObjectId],
    ) -> Result<Vec<NativeStoredObject>, PostgresError> {
        self.stored_objects(repo_id, zones, ids, true).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_stored_object_reads"))]
    pub async fn stored_objects(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        ids: &[ObjectId],
        published_only: bool,
    ) -> Result<Vec<NativeStoredObject>, PostgresError> {
        if zones.is_empty() || ids.is_empty() {
            return Ok(Vec::new());
        }
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT object.zone_id, object.object_id, object.slab_id, object.storage_kind,
                            object.size_bytes, slab.object_key
                     FROM scope_vcs_objects object
                     LEFT JOIN scope_vcs_slabs slab ON slab.repo_id = object.repo_id
                       AND slab.zone_id = object.zone_id AND slab.slab_id = object.slab_id
                     WHERE object.repo_id = $1 AND object.zone_id = ANY($2::text[])
                       AND object.object_id = ANY($3::text[]) AND (NOT $4 OR {PUBLISHED})
                     ORDER BY object.zone_id, object.object_id"
                ),
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    hex_ids(ids).into(),
                    published_only.into(),
                ],
            ))
            .await?
            .iter()
            .map(stored_object)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_slab_object_ids"))]
    pub async fn slab_object_ids(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        slab_id: &str,
    ) -> Result<Vec<ObjectId>, PostgresError> {
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT object.object_id FROM scope_vcs_objects object
                     WHERE object.repo_id = $1 AND object.zone_id = $2 AND object.slab_id = $3
                       AND {PUBLISHED}
                     ORDER BY object.object_id"
                ),
                vec![repo_id.into(), zone.as_str().into(), slab_id.into()],
            ))
            .await?
            .into_iter()
            .map(|row| object_id(&row.try_get::<String>("", "object_id")?))
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_inline_object_bytes"))]
    pub async fn inline_object_bytes(
        &self,
        repo_id: &str,
        wanted: &[(ZoneId, ObjectId)],
    ) -> Result<BTreeMap<(ZoneId, ObjectId), Vec<u8>>, PostgresError> {
        if wanted.is_empty() {
            return Ok(BTreeMap::new());
        }
        let (zones, ids): (Vec<String>, Vec<String>) = wanted
            .iter()
            .map(|(zone, id)| (zone.as_str().to_string(), id.to_hex()))
            .unzip();
        self.db
            .query_all_raw(statement(
                "SELECT object.zone_id, object.object_id, object.inline_bytes
                 FROM unnest($2::text[], $3::text[]) AS wanted(zone_id, object_id)
                 JOIN scope_vcs_objects object ON object.repo_id = $1
                   AND object.zone_id = wanted.zone_id AND object.object_id = wanted.object_id
                 WHERE object.storage_kind = 'inline'",
                vec![repo_id.into(), zones.into(), ids.into()],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    (
                        zone(row.try_get("", "zone_id")?)?,
                        object_id(&row.try_get::<String>("", "object_id")?)?,
                    ),
                    row.try_get("", "inline_bytes")?,
                ))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_is_native"))]
    pub async fn is_native(&self, repo_id: &str) -> Result<bool, PostgresError> {
        super::requests::is_native(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_has_live_files"))]
    pub async fn has_live_files(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<bool, PostgresError> {
        if zones.is_empty() {
            return Ok(false);
        }
        Ok(self
            .db
            .query_one_raw(statement(
                "SELECT 1 AS present FROM scope_vcs_path_versions
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[]) AND is_latest AND NOT deleted
                   AND path <> '/.scope' AND NOT starts_with(path, '/.scope/')
                 LIMIT 1",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?
            .is_some())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_slabs"))]
    pub async fn published_slabs(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        zones: &[ZoneId],
        slab_ids: Option<&[String]>,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let mut values = vec![
            repo_id.into(),
            incarnation_id.into(),
            zone_ids(zones).into(),
        ];
        let filter = match slab_ids {
            Some(ids) => {
                values.push(ids.to_vec().into());
                "AND slab_id = ANY($4::text[])"
            }
            None => "",
        };
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs
                     WHERE repo_id = $1 AND incarnation_id = $2
                       AND zone_id = ANY($3::text[]) {filter} AND max_seq > 0
                       AND EXISTS (
                         SELECT 1 FROM scope_vcs_objects object
                         WHERE object.repo_id = scope_vcs_slabs.repo_id
                           AND object.zone_id = scope_vcs_slabs.zone_id
                           AND object.slab_id = scope_vcs_slabs.slab_id AND {PUBLISHED}
                       )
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
        incarnation_id: &str,
        zone: &ZoneId,
        slab_id: &str,
    ) -> Result<Option<NativeSlabRecord>, PostgresError> {
        self.db
            .query_one_raw(statement(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs
                     WHERE repo_id = $1 AND incarnation_id = $2 AND zone_id = $3
                       AND slab_id = $4 AND max_seq > 0"
                ),
                vec![
                    repo_id.into(),
                    incarnation_id.into(),
                    zone.as_str().into(),
                    slab_id.into(),
                ],
            ))
            .await?
            .as_ref()
            .map(NativeSlabRecord::from_row)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_path_versions_at"))]
    pub async fn path_versions_at(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        paths: &[ScopePath],
        at_seq: u64,
    ) -> Result<BTreeMap<ScopePath, NativePathState>, PostgresError> {
        retention::path_states(self.db.as_ref(), repo_id, zone, paths, at_seq).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_policy_candidates"))]
    pub async fn zone_policy_candidates(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        rules: &NativePolicyRules,
        include_unmatched: bool,
    ) -> Result<Vec<ScopePath>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT DISTINCT path FROM scope_vcs_path_versions
                 WHERE repo_id = $1 AND zone_id = $2 AND NOT deleted AND (
                   (($6 OR cardinality($5::text[]) > 0) AND octet_length(path) <> char_length(path))
                   OR EXISTS (
                     SELECT 1 FROM unnest($5::text[]) AS rule(base)
                     WHERE octet_length(rule.base) <> char_length(rule.base)
                   )
                   OR ($6 AND NOT EXISTS (
                     SELECT 1 FROM unnest($3::text[]) AS rule(base)
                     WHERE path = rule.base
                   ) AND NOT EXISTS (
                     SELECT 1 FROM unnest($4::text[]) AS rule(base)
                     WHERE path = rule.base OR starts_with(path, rule.base || '/')
                   ))
                   OR EXISTS (
                     SELECT 1 FROM unnest($5::text[]) AS rule(base)
                     WHERE lower(path) = lower(rule.base)
                        OR starts_with(lower(path), lower(rule.base) || '/')
                   )
                 )
                 ORDER BY path",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    rules.exact_own.clone().into(),
                    rules.recursive_own.clone().into(),
                    rules.foreign.clone().into(),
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

pub(super) fn stored_object(
    row: &sea_orm::QueryResult,
) -> Result<NativeStoredObject, PostgresError> {
    let location = if row.try_get::<String>("", "storage_kind")? == "inline" {
        NativeObjectLocation::Inline
    } else {
        NativeObjectLocation::Slab {
            slab_id: row.try_get("", "slab_id")?,
            object_key: row.try_get("", "object_key")?,
        }
    };
    Ok(NativeStoredObject {
        zone: zone(row.try_get("", "zone_id")?)?,
        object_id: object_id(&row.try_get::<String>("", "object_id")?)?,
        size_bytes: i64_to_u64(row.try_get("", "size_bytes")?, "object size")?,
        location,
    })
}
