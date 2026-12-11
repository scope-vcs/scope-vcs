use super::{
    commit::{NativeSlabWrite, clear_pending_slabs, fence_repository, lock_repository},
    reads::PUBLISHED,
    rows::{NativeSlabRecord, SLAB_COLUMNS, object_id, statement, zone},
};
use crate::{
    db::{NativeVcsStore, integer_columns::u64_to_i64},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::ObjectId;
use sea_orm::{ConnectionTrait, TransactionTrait};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativePendingSlab {
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub slab_id: String,
    pub object_key: String,
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_inline_objects"))]
    pub async fn inline_objects(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        max_objects: u64,
        max_bytes: u64,
    ) -> Result<Vec<(ObjectId, Vec<u8>)>, PostgresError> {
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT object_id, inline_bytes FROM (
                   SELECT object_id, inline_bytes,
                          sum(octet_length(inline_bytes)) OVER (ORDER BY object_id) AS running,
                          row_number() OVER (ORDER BY object_id) AS position
                   FROM (
                     SELECT object.object_id, object.inline_bytes FROM scope_vcs_objects object
                     WHERE object.repo_id = $1 AND object.zone_id = $2
                       AND object.storage_kind = 'inline' AND {PUBLISHED}
                     ORDER BY object.object_id
                     LIMIT $3
                   ) AS candidate
                 ) AS batch
                 WHERE running <= $4 OR position = 1
                 ORDER BY object_id"
                ),
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    u64_to_i64(max_objects, "inline object limit")?.into(),
                    u64_to_i64(max_bytes, "inline byte limit")?.into(),
                ],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    object_id(&row.try_get::<String>("", "object_id")?)?,
                    row.try_get("", "inline_bytes")?,
                ))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_adopt_inline_objects"))]
    pub async fn move_inline_objects_to_slab(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        slab: &NativeSlabWrite,
        ids: &[ObjectId],
    ) -> Result<(), PostgresError> {
        let key_version = i16::try_from(slab.key_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        let hex = ids.iter().map(ObjectId::to_hex).collect::<Vec<_>>();
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id).await?;
        fence_repository(&tx, repo_id, incarnation_id, None).await?;
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_slabs (
                repo_id, incarnation_id, zone_id, slab_id, object_key, key_version, min_seq,
                max_seq, compressed_bytes, created_at_unix
             )
             SELECT $1, $8, $2, $3, $4, $5,
                    COALESCE(MIN(version.zone_seq), 0), COALESCE(MAX(version.zone_seq), 0),
                    $6, EXTRACT(EPOCH FROM now())::BIGINT
             FROM scope_vcs_path_versions version
             WHERE version.repo_id = $1 AND version.zone_id = $2
               AND version.object_id = ANY($7::text[])",
            vec![
                repo_id.into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                key_version.into(),
                u64_to_i64(slab.compressed_bytes, "slab size")?.into(),
                hex.clone().into(),
                incarnation_id.into(),
            ],
        ))
        .await?;
        let moved = tx
            .execute_raw(statement(
                "UPDATE scope_vcs_objects
                 SET storage_kind = 'slab', slab_id = $3, inline_bytes = NULL
                 WHERE repo_id = $1 AND zone_id = $2 AND storage_kind = 'inline'
                   AND object_id = ANY($4::text[])",
                vec![
                    repo_id.into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                    hex.into(),
                ],
            ))
            .await?
            .rows_affected();
        if moved != ids.len() as u64 {
            return Err(PostgresError::conflict(
                "inline objects changed while they were being compacted",
            ));
        }
        clear_pending_slabs(&tx, std::slice::from_ref(&slab.object_key)).await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_list_orphan_slabs"))]
    pub async fn list_orphan_slabs(
        &self,
        repo_id: &str,
        older_than_unix: i64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        self.orphan_slabs(Some(repo_id), older_than_unix, i64::MAX)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_list_all_orphan_slabs"))]
    pub async fn list_all_orphan_slabs(
        &self,
        older_than_unix: i64,
        limit: u64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let limit = u64_to_i64(limit, "orphan slab limit")?;
        self.orphan_slabs(None, older_than_unix, limit).await
    }

    async fn orphan_slabs(
        &self,
        repo_id: Option<&str>,
        older_than_unix: i64,
        limit: i64,
    ) -> Result<Vec<NativeSlabRecord>, PostgresError> {
        let mut values = vec![older_than_unix.into(), limit.into()];
        let scope = match repo_id {
            Some(repo_id) => {
                values.push(repo_id.into());
                "slab.repo_id = $3"
            }
            None => "TRUE",
        };
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT {SLAB_COLUMNS} FROM scope_vcs_slabs slab
                     WHERE {scope} AND slab.created_at_unix < $1
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_objects object
                         WHERE object.repo_id = slab.repo_id AND object.zone_id = slab.zone_id
                           AND object.slab_id = slab.slab_id
                       )
                     ORDER BY slab.created_at_unix, slab.repo_id, slab.zone_id, slab.slab_id
                     LIMIT $2"
                ),
                values,
            ))
            .await?
            .iter()
            .map(NativeSlabRecord::from_row)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_delete_orphan_slab_row"))]
    pub async fn delete_orphan_slab_row(
        &self,
        slab: &NativeSlabRecord,
    ) -> Result<bool, PostgresError> {
        let deleted = self
            .db
            .execute_raw(statement(
                "DELETE FROM scope_vcs_slabs slab
                 WHERE slab.repo_id = $1 AND slab.incarnation_id = $2 AND slab.zone_id = $3
                   AND slab.slab_id = $4 AND slab.object_key = $5
                   AND NOT EXISTS (
                     SELECT 1 FROM scope_vcs_objects object
                     WHERE object.repo_id = slab.repo_id AND object.zone_id = slab.zone_id
                       AND object.slab_id = slab.slab_id
                   )",
                vec![
                    slab.repo_id.as_str().into(),
                    slab.incarnation_id.as_str().into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                    slab.object_key.as_str().into(),
                ],
            ))
            .await?
            .rows_affected();
        Ok(deleted == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_record_pending_slab"))]
    pub async fn record_pending_slab(&self, slab: &NativePendingSlab) -> Result<(), PostgresError> {
        self.db
            .execute_raw(statement(
                "INSERT INTO scope_vcs_pending_slabs (
                    object_key, repo_id, incarnation_id, zone_id, slab_id, created_at_unix
                 ) VALUES ($1, $2, $3, $4, $5, EXTRACT(EPOCH FROM now())::BIGINT)
                 ON CONFLICT (object_key) DO UPDATE SET created_at_unix = EXCLUDED.created_at_unix
                 WHERE NOT scope_vcs_pending_slabs.reclaiming",
                vec![
                    slab.object_key.as_str().into(),
                    slab.repo_id.as_str().into(),
                    slab.incarnation_id.as_str().into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                ],
            ))
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_delete_pending_slab"))]
    pub async fn delete_pending_slab(&self, object_key: &str) -> Result<bool, PostgresError> {
        Ok(self
            .db
            .execute_raw(statement(
                "DELETE FROM scope_vcs_pending_slabs WHERE object_key = $1",
                vec![object_key.into()],
            ))
            .await?
            .rows_affected()
            == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_claim_pending_slab"))]
    pub async fn claim_pending_slab_for_reclaim(
        &self,
        slab: &NativePendingSlab,
        cutoff_unix: i64,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, &slab.repo_id).await?;
        let claimed = tx
            .execute_raw(statement(
                "UPDATE scope_vcs_pending_slabs pending SET reclaiming = TRUE
                 WHERE pending.object_key = $1 AND pending.repo_id = $3
                   AND pending.zone_id = $4 AND pending.slab_id = $5
                   AND (pending.reclaiming OR pending.created_at_unix < $2)
                   AND NOT EXISTS (SELECT 1 FROM scope_vcs_history_segments WHERE object_key = $1)
                   AND NOT EXISTS (
                     SELECT 1 FROM scope_vcs_slabs slab
                     WHERE slab.repo_id = $3 AND slab.zone_id = $4 AND slab.slab_id = $5
                       AND slab.object_key = $1
                   )",
                vec![
                    slab.object_key.as_str().into(),
                    cutoff_unix.into(),
                    slab.repo_id.as_str().into(),
                    slab.zone.as_str().into(),
                    slab.slab_id.as_str().into(),
                ],
            ))
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(claimed == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_expired_pending_slabs"))]
    pub async fn expired_pending_slabs(
        &self,
        repo_id: Option<&str>,
        older_than_unix: i64,
        limit: u64,
    ) -> Result<Vec<NativePendingSlab>, PostgresError> {
        let mut values = vec![
            older_than_unix.into(),
            u64_to_i64(limit, "pending slab limit")?.into(),
        ];
        let scope = match repo_id {
            Some(repo_id) => {
                values.push(repo_id.into());
                "pending.repo_id = $3"
            }
            None => "TRUE",
        };
        self.db
            .query_all_raw(statement(
                &format!(
                    "SELECT pending.repo_id, pending.incarnation_id, pending.zone_id,
                            pending.slab_id, pending.object_key
                     FROM scope_vcs_pending_slabs pending
                     WHERE {scope} AND pending.created_at_unix < $1
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_history_segments h WHERE h.object_key = pending.object_key
                       )
                       AND NOT EXISTS (
                         SELECT 1 FROM scope_vcs_slabs slab
                         WHERE slab.repo_id = pending.repo_id
                           AND slab.zone_id = pending.zone_id
                           AND slab.slab_id = pending.slab_id
                           AND slab.object_key = pending.object_key
                       )
                     ORDER BY pending.created_at_unix, pending.object_key
                     LIMIT $2"
                ),
                values,
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok(NativePendingSlab {
                    repo_id: row.try_get("", "repo_id")?,
                    incarnation_id: row.try_get("", "incarnation_id")?,
                    zone: zone(row.try_get("", "zone_id")?)?,
                    slab_id: row.try_get("", "slab_id")?,
                    object_key: row.try_get("", "object_key")?,
                })
            })
            .collect()
    }
}
