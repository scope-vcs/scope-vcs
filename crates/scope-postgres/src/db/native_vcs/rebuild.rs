use super::{
    commit::{
        NativeCommit, commit_zones, fence_repository, lock_repository, write_objects, write_slabs,
    },
    rows::seq,
};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::{CommittedZone, HashDomain, ObjectId, ZoneManifest};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, TransactionTrait, Value,
};
use std::collections::{BTreeMap, BTreeSet};

fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_rebuild_zones"))]
    pub async fn rebuild_zones(
        &self,
        rebuild: NativeCommit,
        purged: BTreeMap<ZoneId, Vec<ScopePath>>,
    ) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, &rebuild.repo_id).await?;
        fence_repository(
            &tx,
            &rebuild.repo_id,
            &rebuild.incarnation_id,
            Some(&rebuild.repo_config),
        )
        .await?;
        for zone in &rebuild.zones {
            let head = zone_head(&tx, &rebuild.repo_id, &zone.zone).await?;
            if head != zone.expected_head {
                return Err(PostgresError::conflict(format!(
                    "zone {} moved during the native zone rebuild; retry",
                    zone.zone
                )));
            }
        }
        let mut dropped = BTreeMap::new();
        for (zone, paths) in &purged {
            dropped.insert(
                zone,
                purge_paths(&tx, &rebuild.repo_id, zone, paths, rebuild.occurred_at_unix).await?,
            );
        }
        let heads = commit_zones(&tx, &rebuild).await?;
        write_slabs(&tx, &rebuild, &heads).await?;
        write_objects(&tx, &rebuild.repo_id, &rebuild.objects).await?;
        for (zone, ids) in dropped {
            drop_unreferenced_objects(&tx, &rebuild.repo_id, zone, ids).await?;
        }
        let purged_zones = purged
            .keys()
            .map(|zone| zone.as_str().to_string())
            .collect::<Vec<_>>();
        tx.execute_raw(statement(
            "UPDATE scope_vcs_zone_frontiers
             SET policy_digest = $2,
                 history_floor_seq = CASE WHEN zone_id = ANY($3::text[]) THEN head_seq - 1
                                          ELSE history_floor_seq END
             WHERE repo_id = $1 AND head_seq > 0",
            vec![
                rebuild.repo_id.as_str().into(),
                rebuild.policy_digest.as_str().into(),
                purged_zones.into(),
            ],
        ))
        .await?;
        if !heads.is_empty() {
            tx.execute_raw(statement(
                "UPDATE scope_repositories
                 SET change_version = change_version + 1,
                     content_version = change_version + 1
                 WHERE id = $1",
                vec![rebuild.repo_id.as_str().into()],
            ))
            .await?;
        }
        tx.commit().await?;
        Ok(heads)
    }
}

async fn zone_head(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
) -> Result<u64, PostgresError> {
    tx.query_one_raw(statement(
        "SELECT head_seq FROM scope_vcs_zone_frontiers WHERE repo_id = $1 AND zone_id = $2",
        vec![repo_id.into(), zone.as_str().into()],
    ))
    .await?
    .map_or(Ok(0), |row| seq(row.try_get("", "head_seq")?))
}

async fn purge_paths(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    paths: &[ScopePath],
    occurred_at_unix: i64,
) -> Result<Vec<String>, PostgresError> {
    let raw = paths
        .iter()
        .map(|path| path.as_str().to_string())
        .collect::<Vec<_>>();
    let dropped = tx
        .query_all_raw(statement(
            "DELETE FROM scope_vcs_path_versions
             WHERE repo_id = $1 AND zone_id = $2 AND path = ANY($3::text[])
             RETURNING object_id",
            vec![repo_id.into(), zone.as_str().into(), raw.clone().into()],
        ))
        .await?
        .into_iter()
        .filter_map(|row| row.try_get::<Option<String>>("", "object_id").transpose())
        .collect::<Result<BTreeSet<_>, _>>()?;
    tx.execute_raw(statement(
        "UPDATE scope_vcs_delta_log
         SET ops_json = (
           SELECT COALESCE(jsonb_agg(kept.op ORDER BY kept.position), '[]'::jsonb)
           FROM jsonb_array_elements(ops_json) WITH ORDINALITY AS kept(op, position)
           WHERE NOT (kept.op->>'path' = ANY($3::text[]))
         )
         WHERE repo_id = $1 AND zone_id = $2 AND EXISTS (
           SELECT 1 FROM jsonb_array_elements(ops_json) AS purged(op)
           WHERE purged.op->>'path' = ANY($3::text[])
         )",
        vec![repo_id.into(), zone.as_str().into(), raw.into()],
    ))
    .await?;
    let stored = tx
        .query_one_raw(statement(
            "SELECT manifest_bytes FROM scope_vcs_zone_manifests
             WHERE repo_id = $1 AND zone_id = $2",
            vec![repo_id.into(), zone.as_str().into()],
        ))
        .await?;
    if let Some(row) = stored {
        let manifest =
            ZoneManifest::decode_canonical(&row.try_get::<Vec<u8>>("", "manifest_bytes")?)
                .map_err(PostgresError::internal)?;
        let kept = manifest
            .into_entries()
            .into_iter()
            .filter(|entry| !paths.contains(&entry.path))
            .collect();
        let encoded = ZoneManifest::from_entries(kept)
            .map_err(PostgresError::internal)?
            .encode_canonical();
        tx.execute_raw(statement(
            "UPDATE scope_vcs_zone_manifests
             SET manifest_id = $3, manifest_bytes = $4, updated_at_unix = $5
             WHERE repo_id = $1 AND zone_id = $2",
            vec![
                repo_id.into(),
                zone.as_str().into(),
                ObjectId::hash(HashDomain::Manifest, &encoded)
                    .to_hex()
                    .into(),
                encoded.into(),
                occurred_at_unix.max(0).into(),
            ],
        ))
        .await?;
    }
    Ok(dropped.into_iter().collect())
}

async fn drop_unreferenced_objects(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    ids: Vec<String>,
) -> Result<(), PostgresError> {
    if ids.is_empty() {
        return Ok(());
    }
    tx.execute_raw(statement(
        "DELETE FROM scope_vcs_objects
         WHERE repo_id = $1 AND zone_id = $2 AND object_id = ANY($3::text[])
           AND object_id NOT IN (
             SELECT object_id FROM scope_vcs_path_versions
             WHERE repo_id = $1 AND zone_id = $2 AND object_id = ANY($3::text[])
           )",
        vec![repo_id.into(), zone.as_str().into(), ids.into()],
    ))
    .await?;
    Ok(())
}
