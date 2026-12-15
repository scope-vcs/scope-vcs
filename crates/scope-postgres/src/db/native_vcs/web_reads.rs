use super::rows::{NativeRowExt, NativeSlabRecord, SLAB_COLUMNS};
use super::rows::{path_entry, seq_column, zone_ids};
use crate::db::sql::{IntColExt, PgConnExt, RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::{ZoneEntry, policy_digest};
use sea_orm::{ConnectionTrait, QueryResult};
use std::collections::BTreeMap;

const PUBLIC_SCAN_BATCH: i64 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeLiveObjectPayload {
    Missing,
    Inline(Option<Vec<u8>>),
    Slab {
        slab_id: String,
        object_key: String,
        compressed_bytes: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeLivePathObject {
    pub zone: ZoneId,
    pub entry: ZoneEntry,
    pub object_size_bytes: Option<u64>,
    pub payload: NativeLiveObjectPayload,
}

fn stored_path(row: &QueryResult) -> Result<ScopePath, PostgresError> {
    ScopePath::parse(&row.col::<String>("path")?).map_err(PostgresError::internal)
}

pub(in crate::db) async fn public_files_visible(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    config: &RepoConfig,
) -> Result<bool, PostgresError> {
    match config.views().anyone() {
        Some(anyone) => view_files_visible(conn, repo_id, config, anyone).await,
        None => Ok(false),
    }
}

pub(in crate::db) fn files_probe_columns(
    gate: &str,
    repo: &str,
    digest: &str,
    zones: &str,
) -> String {
    format!(
        "({gate} AND EXISTS (
            SELECT 1 FROM scope_vcs_zone_frontiers
            WHERE repo_id = {repo} AND head_seq > 0 AND policy_digest <> {digest}
        )) AS files_stale,
        ({gate} AND EXISTS (
            SELECT 1 FROM scope_vcs_path_versions
            WHERE repo_id = {repo} AND zone_id = ANY({zones}::text[]) AND is_latest AND NOT deleted
              AND path <> '/.scope' AND NOT starts_with(path, '/.scope/')
        )) AS files_present"
    )
}

pub(in crate::db) fn files_probe_values(
    config: &RepoConfig,
    view: &ViewId,
) -> (String, Vec<String>) {
    let zones = config
        .views()
        .view_zones(view)
        .into_iter()
        .collect::<Vec<_>>();
    (policy_digest(config), zone_ids(&zones))
}

pub(in crate::db) async fn view_files_visible(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    config: &RepoConfig,
    view: &ViewId,
) -> Result<bool, PostgresError> {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let (digest, zones) = files_probe_values(config, view);
    let probe = conn
        .pg_one(
            SQL.get_or_init(|| format!("SELECT {}", files_probe_columns("TRUE", "$1", "$2", "$3"))),
            vec![repo_id.into(), digest.into(), zones.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("Postgres did not return a row"))?;
    files_visible_after_probe(conn, repo_id, config, view, &probe).await
}

pub(in crate::db) async fn files_visible_after_probe(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    config: &RepoConfig,
    view: &ViewId,
    probe: &QueryResult,
) -> Result<bool, PostgresError> {
    if !probe.col::<bool>("files_stale")? {
        return probe.col::<bool>("files_present");
    }
    let views = config.views();
    let mut after = String::new();
    loop {
        let rows = conn
            .pg_all(
                "SELECT path FROM scope_vcs_path_versions
                 WHERE repo_id = $1 AND is_latest AND NOT deleted
                   AND path COLLATE \"C\" > $2
                   AND path <> '/.scope' AND NOT starts_with(path, '/.scope/')
                 ORDER BY path COLLATE \"C\"
                 LIMIT $3",
                vec![
                    repo_id.into(),
                    after.clone().into(),
                    PUBLIC_SCAN_BATCH.into(),
                ],
            )
            .await?;
        let exhausted = (rows.len() as i64) < PUBLIC_SCAN_BATCH;
        for row in &rows {
            let path = stored_path(row)?;
            if views.shows(view, &path, &config.label_for_path(&path)) {
                return Ok(true);
            }
            after = path.as_str().to_string();
        }
        if exhausted {
            return Ok(false);
        }
    }
}

pub(in crate::db) fn live_path_object_from_row(
    path: &ScopePath,
    row: &QueryResult,
) -> Result<Option<NativeLivePathObject>, PostgresError> {
    let Some(zone_raw) = row.col::<Option<String>>("zone_id")? else {
        return Ok(None);
    };
    let Some(entry) = path_entry(path.clone(), row)? else {
        return Ok(None);
    };
    let zone = ZoneId::parse(&zone_raw)?;
    let storage_kind: Option<String> = row.col("storage_kind")?;
    let object_size_bytes = row
        .col::<Option<i64>>("object_size_bytes")?
        .map(|size| size.to_u64("object size"))
        .transpose()?;
    let payload = match storage_kind.as_deref() {
        None => NativeLiveObjectPayload::Missing,
        Some("inline") => NativeLiveObjectPayload::Inline(row.col("inline_bytes")?),
        Some(_) => NativeLiveObjectPayload::Slab {
            slab_id: row.col("slab_id")?,
            object_key: row.col("object_key")?,
            compressed_bytes: row.u64("compressed_bytes", "slab size")?,
        },
    };
    Ok(Some(NativeLivePathObject {
        zone,
        entry,
        object_size_bytes,
        payload,
    }))
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_public_files_visible"))]
    pub async fn public_files_visible(
        &self,
        repo_id: &str,
        config: &RepoConfig,
    ) -> Result<bool, PostgresError> {
        public_files_visible(self.db.as_ref(), repo_id, config).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_live_path_object"))]
    pub async fn live_path_object(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        path: &ScopePath,
        max_inline_bytes: u64,
    ) -> Result<Vec<NativeLivePathObject>, PostgresError> {
        if zones.is_empty() {
            return Ok(Vec::new());
        }
        let max_inline = max_inline_bytes.to_i64("max inline bytes")?;
        let mut found = Vec::new();
        for row in self
            .db
            .pg_all(
                "SELECT pv.zone_id, pv.mode, pv.object_id, pv.size_bytes, pv.deleted,
                        obj.storage_kind, obj.slab_id, obj.size_bytes AS object_size_bytes,
                        CASE
                          WHEN obj.storage_kind = 'inline' AND pv.size_bytes <= $4 THEN obj.inline_bytes
                          ELSE NULL
                        END AS inline_bytes,
                        slab.object_key, slab.compressed_bytes
                 FROM scope_vcs_path_versions pv
                 LEFT JOIN scope_vcs_objects obj
                   ON obj.repo_id = pv.repo_id AND obj.zone_id = pv.zone_id
                  AND obj.object_id = pv.object_id
                 LEFT JOIN scope_vcs_slabs slab
                   ON slab.repo_id = obj.repo_id AND slab.zone_id = obj.zone_id
                  AND slab.slab_id = obj.slab_id
                 WHERE pv.repo_id = $1 AND pv.zone_id = ANY($2::text[]) AND pv.path = $3
                   AND pv.is_latest AND NOT pv.deleted
                 ORDER BY pv.zone_id",
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    path.as_str().into(),
                    max_inline.into(),
                ],
            )
            .await?
        {
            if let Some(object) = live_path_object_from_row(path, &row)? {
                found.push(object);
            }
        }
        Ok(found)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_live_large_web_slabs"))]
    pub async fn live_large_web_slabs(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        zones: &[ZoneId],
        max_object_bytes: u64,
        min_exclusive_bytes: u64,
        limit: usize,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        if zones.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.db
            .pg_all(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs slab
                     WHERE slab.repo_id = $1 AND slab.incarnation_id = $2
                       AND slab.zone_id = ANY($3::text[]) AND slab.max_seq > 0
                       AND slab.compressed_bytes > $5
                       AND EXISTS (
                         SELECT 1 FROM scope_vcs_objects obj
                         JOIN scope_vcs_path_versions pv
                           ON pv.repo_id = obj.repo_id AND pv.zone_id = obj.zone_id
                          AND pv.object_id = obj.object_id
                         WHERE obj.repo_id = slab.repo_id AND obj.zone_id = slab.zone_id
                           AND obj.slab_id = slab.slab_id
                           AND pv.is_latest AND NOT pv.deleted AND pv.size_bytes <= $4
                       )
                     ORDER BY slab.compressed_bytes DESC, slab.max_seq DESC, slab.zone_id, slab.slab_id
                     LIMIT $6"
                ),
                vec![
                    repo_id.into(),
                    incarnation_id.into(),
                    zone_ids(zones).into(),
                    max_object_bytes.to_i64("max object size")?.into(),
                    min_exclusive_bytes.to_i64("slab size threshold")?.into(),
                    (limit as i64).into(),
                ],
            )
            .await?
            .iter()
            .map(NativeSlabRecord::from_row)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_seqs_at"))]
    pub async fn zone_seqs_at(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        repo_seq: u64,
    ) -> Result<BTreeMap<ZoneId, u64>, PostgresError> {
        if zones.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut seqs = BTreeMap::new();
        for row in self
            .db
            .pg_all(
                "SELECT wanted.zone_id, log.zone_seq
                 FROM unnest($2::text[]) AS wanted(zone_id)
                 CROSS JOIN LATERAL (
                   SELECT zone_seq FROM scope_vcs_delta_log
                   WHERE repo_id = $1 AND zone_id = wanted.zone_id AND repo_seq <= $3
                   ORDER BY zone_seq DESC
                   LIMIT 1
                 ) AS log",
                vec![
                    repo_id.into(),
                    zone_ids(zones).into(),
                    seq_column(repo_seq)?.into(),
                ],
            )
            .await?
        {
            seqs.insert(row.zone("zone_id")?, row.seq("zone_seq")?);
        }
        Ok(seqs)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_zone_entries_at"))]
    pub async fn zone_entries_at(
        &self,
        repo_id: &str,
        zone_id: &ZoneId,
        at_seq: u64,
    ) -> Result<Vec<ZoneEntry>, PostgresError> {
        zone_entries_at(self.db.as_ref(), repo_id, zone_id, at_seq).await
    }
}

pub(super) async fn zone_entries_at(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    zone_id: &ZoneId,
    at_seq: u64,
) -> Result<Vec<ZoneEntry>, PostgresError> {
    let mut entries = Vec::new();
    for row in conn
        .pg_all(
            "SELECT path, mode, object_id, size_bytes, deleted
             FROM (
               SELECT DISTINCT ON (path) path, mode, object_id, size_bytes, deleted
               FROM scope_vcs_path_versions
               WHERE repo_id = $1 AND zone_id = $2 AND zone_seq <= $3
               ORDER BY path, zone_seq DESC
             ) AS version
             WHERE NOT deleted ORDER BY path COLLATE \"C\"",
            vec![
                repo_id.into(),
                zone_id.as_str().into(),
                seq_column(at_seq)?.into(),
            ],
        )
        .await?
    {
        if let Some(entry) = path_entry(stored_path(&row)?, &row)? {
            entries.push(entry);
        }
    }
    Ok(entries)
}

pub(in crate::db) async fn live_entries(
    conn: &impl ConnectionTrait,
    repo_id: &str,
) -> Result<Vec<(ZoneId, ZoneEntry)>, PostgresError> {
    let mut entries = Vec::new();
    for row in conn
        .pg_all(
            "SELECT zone_id, path, mode, object_id, size_bytes, deleted
             FROM scope_vcs_path_versions
             WHERE repo_id = $1 AND is_latest AND NOT deleted
             ORDER BY path, zone_id",
            vec![repo_id.into()],
        )
        .await?
    {
        if let Some(entry) = path_entry(stored_path(&row)?, &row)? {
            entries.push((row.zone("zone_id")?, entry));
        }
    }
    Ok(entries)
}
