use super::rows::NativeRowExt;
use super::{
    manifests::assembled_manifest,
    retention,
    rows::{
        NativeSlabRecord, SLAB_COLUMNS, change_id, object_id, path_entry, seq_column, zone_ids,
    },
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{
    db::{NativeVcsStore, begin_metadata_read_snapshot},
    error::PostgresError,
};
use scope_domain::{policy::ScopePath, repo_config::RepoConfig, views::ZoneId};
use scope_vcs::{ChangeId, ObjectId, ZoneEntry};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use std::collections::BTreeMap;

const MAX_PATH_PROBES: usize = 10_000;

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

pub type NativePathAt = (ZoneId, u64, ScopePath);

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

pub(super) const PUBLISHED: &str = "EXISTS (
    SELECT 1 FROM scope_vcs_path_versions version
    WHERE version.repo_id = object.repo_id AND version.zone_id = object.zone_id
      AND version.object_id = object.object_id
)";

const PUBLISHED_ONCE_PER_OBJECT: &str = "CROSS JOIN LATERAL (
    SELECT 1 FROM scope_vcs_path_versions version
    WHERE version.object_id IS NOT NULL
      AND (version.repo_id, version.zone_id, version.object_id)
          BETWEEN (object.repo_id, object.zone_id, object.object_id)
              AND (object.repo_id, object.zone_id, object.object_id)
    ORDER BY version.repo_id, version.zone_id, version.object_id
    LIMIT 1
) published";

fn hex_ids(ids: &[ObjectId]) -> Vec<String> {
    ids.iter().map(ObjectId::to_hex).collect()
}

pub struct NativeCheckoutSnapshot {
    pub(super) tx: DatabaseTransaction,
    pub(super) repo_id: String,
    pub heads: BTreeMap<ZoneId, NativeZoneHead>,
    pub change_id: Option<ChangeId>,
}

impl NativeCheckoutSnapshot {
    pub async fn finish(self) -> Result<(), PostgresError> {
        self.tx.commit().await?;
        Ok(())
    }

    pub async fn frontiers(&self) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        let zones = self.heads.keys().cloned().collect::<Vec<_>>();
        read_frontiers(&self.tx, &self.repo_id, &zones, Some(&zones)).await
    }
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_ensure_repository_unchanged"))]
    pub async fn ensure_repository_unchanged(
        &self,
        repo_id: &str,
        incarnation: &str,
        policy: &str,
    ) -> Result<(), PostgresError> {
        ensure_repository_unchanged(self.db.as_ref(), repo_id, incarnation, policy).await
    }

    pub async fn checkout_snapshot(
        &self,
        repo_id: &str,
        incarnation: &str,
        policy: &str,
        zones: &[ZoneId],
    ) -> Result<NativeCheckoutSnapshot, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        ensure_repository_unchanged(&tx, repo_id, incarnation, policy).await?;
        let mut heads = empty_heads(zones);
        let mut latest = None;
        for row in tx
            .pg_all(
                "SELECT zone_id, head_seq, history_floor_seq, policy_digest, last_change_id
             FROM scope_vcs_zone_frontiers
             WHERE repo_id = $1 AND zone_id = ANY($2::text[])
             ORDER BY last_repo_seq DESC NULLS LAST",
                vec![repo_id.into(), zone_ids(zones).into()],
            )
            .await?
        {
            let head = zone_head(&row)?;
            if head.head_seq > 0 && head.policy_digest != policy {
                return Err(PostgresError::conflict(
                    "zone visibility policy changed during checkout; retry",
                ));
            }
            if latest.is_none()
                && let Some(id) = row.col::<Option<String>>("last_change_id")?
            {
                latest = Some(change_id(&id)?);
            }
            heads.insert(row.zone("zone_id")?, head);
        }
        Ok(NativeCheckoutSnapshot {
            tx,
            repo_id: repo_id.to_owned(),
            heads,
            change_id: latest,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_heads"))]
    pub async fn zone_heads(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneHead>, PostgresError> {
        self.read_zone_heads(repo_id, zones, Some(zones)).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_all_zone_heads"))]
    pub async fn all_zone_heads(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeZoneHead>, PostgresError> {
        self.read_zone_heads(repo_id, zones, None).await
    }

    async fn read_zone_heads(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        only: Option<&[ZoneId]>,
    ) -> Result<BTreeMap<ZoneId, NativeZoneHead>, PostgresError> {
        let mut heads = empty_heads(zones);
        for row in self
            .db
            .pg_all(
                "SELECT zone_id, head_seq, history_floor_seq, policy_digest
                 FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND ($2::text[] IS NULL OR zone_id = ANY($2::text[]))",
                vec![repo_id.into(), only.map(zone_ids).into()],
            )
            .await?
        {
            heads.insert(row.zone("zone_id")?, zone_head(&row)?);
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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_manifest_ids"))]
    pub async fn zone_manifest_ids(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, ObjectId>, PostgresError> {
        self.db
            .pg_all(
                "SELECT zone_id, manifest_id FROM scope_vcs_zone_manifests
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[])",
                vec![repo_id.into(), zone_ids(zones).into()],
            )
            .await?
            .into_iter()
            .map(|row| Ok((row.zone("zone_id")?, row.oid("manifest_id")?)))
            .collect()
    }

    async fn frontier_snapshot(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        only: Option<&[ZoneId]>,
    ) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let frontiers = read_frontiers(&tx, repo_id, zones, only).await?;
        tx.commit().await?;
        Ok(frontiers)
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
            .pg_all(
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
            )
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    (row.zone("zone_id")?, row.oid("object_id")?),
                    row.u64("size_bytes", "object size")?,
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
            .pg_all(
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
            )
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
        incarnation_id: &str,
    ) -> Result<Vec<ObjectId>, PostgresError> {
        self.db
            .pg_all(&format!(
                    "SELECT object.object_id FROM scope_vcs_objects object
                     {PUBLISHED_ONCE_PER_OBJECT}
                     WHERE object.repo_id = $1 AND object.zone_id = $2 AND object.slab_id = $3
                     UNION ALL
                     SELECT object.object_id FROM scope_vcs_retired_slabs retired
                     JOIN scope_vcs_objects object ON object.repo_id = retired.repo_id
                       AND object.zone_id = retired.zone_id AND object.object_id = ANY(retired.object_ids)
                     {PUBLISHED_ONCE_PER_OBJECT}
                     WHERE retired.repo_id = $1 AND retired.zone_id = $2 AND retired.slab_id = $3
                       AND retired.incarnation_id = $4
                     ORDER BY object_id"
                ), vec![repo_id.into(), zone.as_str().into(), slab_id.into(), incarnation_id.into()])
            .await?
            .into_iter()
            .map(|row| row.oid("object_id"))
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
            .pg_all(
                "SELECT object.zone_id, object.object_id, object.inline_bytes
                 FROM unnest($2::text[], $3::text[]) AS wanted(zone_id, object_id)
                 JOIN scope_vcs_objects object ON object.repo_id = $1
                   AND object.zone_id = wanted.zone_id AND object.object_id = wanted.object_id
                 WHERE object.storage_kind = 'inline'",
                vec![repo_id.into(), zones.into(), ids.into()],
            )
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    (row.zone("zone_id")?, row.oid("object_id")?),
                    row.col("inline_bytes")?,
                ))
            })
            .collect()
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
        let (filter, retired) = match slab_ids {
            Some(ids) => {
                values.push(ids.to_vec().into());
                (
                    "AND slab_id = ANY($4::text[])",
                    format!(
                        "UNION ALL SELECT {SLAB_COLUMNS} FROM scope_vcs_retired_slabs retired
                     CROSS JOIN LATERAL (
                       SELECT 1 FROM scope_vcs_objects object
                       {PUBLISHED_ONCE_PER_OBJECT}
                       WHERE object.repo_id = retired.repo_id AND object.zone_id = retired.zone_id
                         AND object.object_id = ANY(retired.object_ids)
                       LIMIT 1
                     ) stored
                     WHERE repo_id = $1 AND incarnation_id = $2 AND zone_id = ANY($3::text[])
                       AND slab_id = ANY($4::text[]) AND max_seq > 0"
                    ),
                )
            }
            None => ("", String::new()),
        };
        self.db
            .pg_all(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs slab
                     CROSS JOIN LATERAL (
                       SELECT 1 FROM scope_vcs_objects object
                       {PUBLISHED_ONCE_PER_OBJECT}
                       WHERE object.slab_id IS NOT NULL
                         AND (object.repo_id, object.zone_id, object.slab_id)
                             BETWEEN (slab.repo_id, slab.zone_id, slab.slab_id)
                                 AND (slab.repo_id, slab.zone_id, slab.slab_id)
                       ORDER BY object.repo_id, object.zone_id, object.slab_id
                       LIMIT 1
                     ) stored
                     WHERE repo_id = $1 AND incarnation_id = $2
                       AND zone_id = ANY($3::text[]) {filter} AND max_seq > 0
                     {retired}
                     ORDER BY zone_id, min_seq, slab_id"
                ),
                values,
            )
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
            .pg_one(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs
                     WHERE repo_id = $1 AND incarnation_id = $2 AND zone_id = $3
                       AND slab_id = $4 AND max_seq > 0
                     UNION ALL SELECT {SLAB_COLUMNS} FROM scope_vcs_retired_slabs
                     WHERE repo_id = $1 AND incarnation_id = $2 AND zone_id = $3
                       AND slab_id = $4 AND max_seq > 0"
                ),
                vec![
                    repo_id.into(),
                    incarnation_id.into(),
                    zone.as_str().into(),
                    slab_id.into(),
                ],
            )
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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_paths_at"))]
    pub async fn paths_at(
        &self,
        repo_id: &str,
        wanted: &[NativePathAt],
    ) -> Result<BTreeMap<NativePathAt, NativePathState>, PostgresError> {
        let mut states = BTreeMap::new();
        for wanted in wanted.chunks(MAX_PATH_PROBES) {
            let mut zones = Vec::with_capacity(wanted.len());
            let mut paths = Vec::with_capacity(wanted.len());
            let mut seqs = Vec::with_capacity(wanted.len());
            for (zone, seq, path) in wanted {
                zones.push(zone.as_str().to_string());
                paths.push(path.as_str().to_string());
                seqs.push(seq_column(*seq)?);
            }
            for row in self
                .db
                .pg_all(
                    "WITH repo_of_unknown_size AS MATERIALIZED (SELECT $1::text AS id)
                     SELECT probe.zone_id, probe.at_seq, probe.path, version.zone_seq, version.mode,
                            version.object_id, version.size_bytes, version.deleted
                     FROM unnest($2::text[], $3::text[], $4::bigint[])
                       AS probe(zone_id, path, at_seq)
                     CROSS JOIN LATERAL (
                       SELECT zone_seq, mode, object_id, size_bytes, deleted
                       FROM scope_vcs_path_versions
                       WHERE repo_id = (SELECT id FROM repo_of_unknown_size)
                         AND zone_id = probe.zone_id AND path = probe.path
                         AND zone_seq <= probe.at_seq
                       ORDER BY zone_seq DESC
                       LIMIT 1
                     ) AS version",
                    vec![repo_id.into(), zones.into(), paths.into(), seqs.into()],
                )
                .await?
            {
                let path = ScopePath::parse(&row.col::<String>("path")?)
                    .map_err(PostgresError::internal)?;
                let entry = path_entry(path.clone(), &row)?;
                let last_seq = row.seq("zone_seq")?;
                states.insert(
                    (row.zone("zone_id")?, row.seq("at_seq")?, path),
                    NativePathState { last_seq, entry },
                );
            }
        }
        Ok(states)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_policy_candidates"))]
    pub async fn zone_paths(
        &self,
        repo_id: &str,
        zone: &ZoneId,
    ) -> Result<Vec<ScopePath>, PostgresError> {
        self.db
            .pg_all(
                "SELECT DISTINCT path FROM scope_vcs_path_versions
                 WHERE repo_id = $1 AND zone_id = $2 AND NOT deleted",
                vec![repo_id.into(), zone.as_str().into()],
            )
            .await?
            .into_iter()
            .map(|row| {
                ScopePath::parse(row.col::<String>("path")?).map_err(PostgresError::internal)
            })
            .collect()
    }
}

async fn ensure_repository_unchanged(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    incarnation: &str,
    policy: &str,
) -> Result<(), PostgresError> {
    let row = conn
        .pg_one(
            "SELECT repo_config FROM scope_repositories WHERE id = $1 AND incarnation_id = $2",
            vec![repo_id.into(), incarnation.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::not_found("repository not found"))?;
    let config: RepoConfig = row.json("repo_config")?;
    if policy.is_empty() || scope_vcs::policy_digest(&config) != policy {
        return Err(PostgresError::conflict(
            "repository visibility policy changed during the read; retry",
        ));
    }
    Ok(())
}

fn empty_heads(zones: &[ZoneId]) -> BTreeMap<ZoneId, NativeZoneHead> {
    zones
        .iter()
        .map(|zone| (zone.clone(), NativeZoneHead::default()))
        .collect()
}

fn zone_head(row: &sea_orm::QueryResult) -> Result<NativeZoneHead, PostgresError> {
    Ok(NativeZoneHead {
        head_seq: row.seq("head_seq")?,
        history_floor_seq: row.seq("history_floor_seq")?,
        policy_digest: row.col("policy_digest")?,
    })
}

async fn read_frontiers(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zones: &[ZoneId],
    only: Option<&[ZoneId]>,
) -> Result<BTreeMap<ZoneId, NativeZoneFrontier>, PostgresError> {
    let rows = tx
        .pg_all(
            "SELECT frontier.zone_id, frontier.head_seq, manifest.manifest_id,
                        manifest.manifest_bytes, manifest.layout
                 FROM scope_vcs_zone_frontiers frontier
                 LEFT JOIN scope_vcs_zone_manifests manifest
                   ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
                 WHERE frontier.repo_id = $1
                   AND ($2::text[] IS NULL OR frontier.zone_id = ANY($2::text[]))",
            vec![repo_id.into(), only.map(zone_ids).into()],
        )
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
        let zone = row.zone("zone_id")?;
        let manifest_id = row.col::<Option<String>>("manifest_id")?;
        let manifest_id = manifest_id.map(|raw| object_id(&raw)).transpose()?;
        let manifest = if row.col::<Option<String>>("layout")?.as_deref() == Some("chunked") {
            Some(assembled_manifest(tx, repo_id, &zone).await?)
        } else {
            row.col("manifest_bytes")?
        };
        frontiers.insert(
            zone.clone(),
            NativeZoneFrontier {
                zone,
                head_seq: row.seq("head_seq")?,
                manifest_id,
                manifest,
            },
        );
    }
    Ok(frontiers)
}

pub(super) fn stored_object(
    row: &sea_orm::QueryResult,
) -> Result<NativeStoredObject, PostgresError> {
    let location = if row.col::<String>("storage_kind")? == "inline" {
        NativeObjectLocation::Inline
    } else {
        NativeObjectLocation::Slab {
            slab_id: row.col("slab_id")?,
            object_key: row.col("object_key")?,
        }
    };
    Ok(NativeStoredObject {
        zone: row.zone("zone_id")?,
        object_id: row.oid("object_id")?,
        size_bytes: row.u64("size_bytes", "object size")?,
        location,
    })
}
