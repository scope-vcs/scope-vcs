use super::rows::NativeRowExt;
use super::rows::{path_entry, seq_column, zone_ids};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::{ZoneEntry, policy_digest};
use sea_orm::{ConnectionTrait, QueryResult};
use std::collections::{BTreeMap, BTreeSet};

const PUBLIC_SCAN_BATCH: i64 = 1000;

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

pub(in crate::db) async fn repositories_with_public_files(
    conn: &impl ConnectionTrait,
    repositories: &[(String, RepoConfig)],
) -> Result<BTreeSet<String>, PostgresError> {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let mut asked = BTreeMap::new();
    let (mut repo_ids, mut digests, mut zone_lists) = (Vec::new(), Vec::new(), Vec::new());
    for (repo_id, config) in repositories {
        let Some(anyone) = config.views().anyone() else {
            continue;
        };
        let (digest, zones) = files_probe_values(config, anyone);
        repo_ids.push(repo_id.clone());
        digests.push(digest);
        zone_lists.push(zones.join(","));
        asked.insert(repo_id.as_str(), (config, anyone));
    }
    if asked.is_empty() {
        return Ok(BTreeSet::new());
    }
    let probes = conn
        .pg_all(
            SQL.get_or_init(|| {
                format!(
                    "SELECT asked.repo_id, {}
                     FROM unnest($1::text[], $2::text[], $3::text[])
                       AS asked(repo_id, digest, zones)",
                    files_probe_columns(
                        "TRUE",
                        "asked.repo_id",
                        "asked.digest",
                        "string_to_array(asked.zones, ',')",
                    )
                )
            }),
            vec![repo_ids.into(), digests.into(), zone_lists.into()],
        )
        .await?;
    let mut visible = BTreeSet::new();
    for probe in probes {
        let repo_id = probe.col::<String>("repo_id")?;
        let Some((config, anyone)) = asked.get(repo_id.as_str()) else {
            continue;
        };
        if files_visible_after_probe(conn, &repo_id, config, anyone, &probe).await? {
            visible.insert(repo_id);
        }
    }
    Ok(visible)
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
            WITH wanted AS MATERIALIZED (
                SELECT {repo}::text AS repo_id, unnest({zones}::text[]) AS zone_id
            )
            SELECT 1 FROM wanted CROSS JOIN LATERAL (
                SELECT 1 FROM scope_vcs_path_versions file
                WHERE file.repo_id = wanted.repo_id AND file.zone_id = wanted.zone_id
                  AND file.is_latest AND NOT file.deleted
                  AND file.path <> '/.scope' AND NOT starts_with(file.path, '/.scope/')
                ORDER BY file.path
                LIMIT 1
            ) first_file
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

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_public_files_visible"))]
    pub async fn public_files_visible(
        &self,
        repo_id: &str,
        config: &RepoConfig,
    ) -> Result<bool, PostgresError> {
        public_files_visible(self.db.as_ref(), repo_id, config).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_live_path"))]
    pub async fn live_path(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
        path: &ScopePath,
    ) -> Result<Vec<(ZoneId, ZoneEntry)>, PostgresError> {
        if zones.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for row in self
            .db
            .pg_all(
                "SELECT zone_id, mode, object_id, size_bytes, deleted
                 FROM scope_vcs_path_versions
                 WHERE repo_id = $1 AND zone_id = ANY($2::text[]) AND path = $3
                   AND is_latest AND NOT deleted
                 ORDER BY zone_id",
                vec![repo_id.into(), zone_ids(zones).into(), path.as_str().into()],
            )
            .await?
        {
            if let Some(entry) = path_entry(path.clone(), &row)? {
                found.push((row.zone("zone_id")?, entry));
            }
        }
        Ok(found)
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
               SELECT DISTINCT ON (path COLLATE \"C\") path, mode, object_id, size_bytes, deleted
               FROM scope_vcs_path_versions
               WHERE repo_id = $1 AND zone_id = $2 AND zone_seq <= $3
               ORDER BY path COLLATE \"C\", zone_seq DESC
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
