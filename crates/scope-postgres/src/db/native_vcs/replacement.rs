use super::{
    commit::{NativeSlabWrite, clear_pending_slabs, fence_repository, lock_repository},
    rows::{NativeSlabRecord, SLAB_COLUMNS, object_id},
};
use crate::db::statement;
use crate::{
    db::{
        NativeVcsStore,
        integer_columns::{i64_to_u64, u64_to_i64},
    },
    error::PostgresError,
};
use scope_vcs::{ObjectId, slab_storage_key};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait, Value};
use std::collections::BTreeMap;

pub struct NativeSlabReplacement {
    pub source: NativeSlabRecord,
    pub source_version: u32,
    pub target_version: u32,
    pub objects: BTreeMap<ObjectId, u64>,
    attempt: i64,
}

fn identity(slab: &NativeSlabRecord) -> Vec<Value> {
    vec![
        slab.repo_id.as_str().into(),
        slab.zone.as_str().into(),
        slab.slab_id.as_str().into(),
    ]
}

async fn members(
    tx: &DatabaseTransaction,
    slab: &NativeSlabRecord,
) -> Result<BTreeMap<ObjectId, u64>, PostgresError> {
    tx.query_all_raw(statement(
        "SELECT object_id, size_bytes FROM scope_vcs_objects
         WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3 LIMIT 100001",
        identity(slab),
    ))
    .await?
    .into_iter()
    .map(|row| {
        Ok((
            object_id(&row.try_get::<String>("", "object_id")?)?,
            i64_to_u64(row.try_get("", "size_bytes")?, "slab object size")?,
        ))
    })
    .collect()
}

impl NativeVcsStore {
    pub async fn claim_slab_replacement(
        &self,
        active_version: u32,
        repos: Vec<String>,
    ) -> Result<Option<NativeSlabReplacement>, PostgresError> {
        let active = i16::try_from(active_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        let tx = self.db.begin().await?;
        let Some(queue) = tx
            .query_one_raw(statement(
                "WITH due AS (
               SELECT q.repo_id, q.incarnation_id FROM scope_vcs_slab_maintenance q
               JOIN scope_repositories r ON r.id = q.repo_id AND r.incarnation_id = q.incarnation_id
               WHERE q.repo_id=ANY($2::text[]) AND NOT q.backup_hold
                 AND q.halted_on IS NULL AND q.next_run_at <= now()
                 AND (q.repack OR q.target_key_version = $1)
               ORDER BY q.next_run_at, q.repo_id LIMIT 1 FOR UPDATE OF q SKIP LOCKED
             )
             UPDATE scope_vcs_slab_maintenance q
             SET attempt = attempt + 1, next_run_at = now() + interval '15 minutes'
             FROM due WHERE q.repo_id = due.repo_id AND q.incarnation_id = due.incarnation_id
             RETURNING q.*, COALESCE(q.target_key_version = $1, false) AS rotate",
                vec![active.into(), repos.into()],
            ))
            .await?
        else {
            return Ok(None);
        };
        let repo: String = queue.try_get("", "repo_id")?;
        let incarnation: String = queue.try_get("", "incarnation_id")?;
        let budget: i64 = queue.try_get("", "byte_budget")?;
        let page = tx
            .query_all_raw(statement(
                format!(
                    "SELECT page.*, live.objects, live.within_budget
                     FROM (
                       SELECT {SLAB_COLUMNS}, key_version, checked_objects FROM scope_vcs_slabs
                       WHERE repo_id = $1 AND incarnation_id = $2 AND (zone_id, slab_id) > ($3, $4)
                       ORDER BY zone_id, slab_id LIMIT 32
                     ) page
                     CROSS JOIN LATERAL (
                       SELECT count(*) AS objects, sum(size_bytes) <= $5::bigint AS within_budget
                       FROM (
                         SELECT size_bytes FROM scope_vcs_objects o WHERE o.repo_id = page.repo_id
                           AND o.zone_id = page.zone_id AND o.slab_id = page.slab_id LIMIT 100001
                       ) members
                     ) live ORDER BY page.zone_id, page.slab_id"
                ),
                vec![
                    repo.as_str().into(),
                    incarnation.as_str().into(),
                    queue.try_get::<String>("", "cursor_zone")?.into(),
                    queue.try_get::<String>("", "cursor_slab")?.into(),
                    budget.into(),
                ],
            ))
            .await?;
        for row in &page {
            let source = NativeSlabRecord::from_row(row)?;
            let version: i16 = row.try_get("", "key_version")?;
            let count: i64 = row.try_get("", "objects")?;
            let rotate = version < active && queue.try_get::<bool>("", "rotate")?;
            if !(rotate || version == active && queue.try_get::<bool>("", "repack")?)
                || !(1..=100_000).contains(&count)
                || source.compressed_bytes > budget as u64
                || !row.try_get::<bool>("", "within_budget")?
                || (!rotate && row.try_get::<Option<i64>>("", "checked_objects")? == Some(count))
            {
                continue;
            }
            let objects = members(&tx, &source).await?;
            if objects.len() as i64 != count
                || objects.values().copied().fold(0_u64, u64::saturating_add) > budget as u64
            {
                continue;
            }
            tx.commit().await?;
            return Ok(Some(NativeSlabReplacement {
                source,
                source_version: version as u32,
                target_version: active_version,
                objects,
                attempt: queue.try_get("", "attempt")?,
            }));
        }
        let cursor = page.last().filter(|_| page.len() == 32);
        let column = |field: &str| -> Result<String, PostgresError> {
            Ok(cursor
                .map(|row| row.try_get("", field))
                .transpose()?
                .unwrap_or_default())
        };
        tx.execute_raw(statement(
            "UPDATE scope_vcs_slab_maintenance SET cursor_zone = $3, cursor_slab = $4, next_run_at = CASE WHEN $3 = '' THEN now() + interval '5 minutes' ELSE now() END
             WHERE repo_id = $1 AND incarnation_id = $2",
            vec![
                repo.into(),
                incarnation.into(),
                column("zone_id")?.into(),
                column("slab_id")?.into(),
            ],
        ))
        .await?;
        tx.commit().await?;
        Ok(None)
    }

    pub async fn halt_slab_replacement(
        &self,
        job: &NativeSlabReplacement,
    ) -> Result<(), PostgresError> {
        halt(self.db.as_ref(), job).await
    }

    pub async fn finish_slab_replacement(
        &self,
        job: &NativeSlabReplacement,
        replacement: Option<&NativeSlabWrite>,
    ) -> Result<(), PostgresError> {
        let source = &job.source;
        let tx = self.db.begin().await?;
        tx.query_one_raw(statement(
            "SELECT 1 FROM scope_vcs_slab_maintenance WHERE repo_id=$1 AND incarnation_id=$2
             AND attempt=$3 AND halted_on IS NULL AND NOT backup_hold FOR UPDATE",
            vec![
                source.repo_id.as_str().into(),
                source.incarnation_id.as_str().into(),
                job.attempt.into(),
            ],
        ))
        .await?
        .ok_or_else(|| {
            PostgresError::conflict("slab replacement lease changed or backup hold is active")
        })?;
        lock_repository(&tx, &source.repo_id).await?;
        fence_repository(&tx, &source.repo_id, &source.incarnation_id, None).await?;
        let current = tx
            .query_one_raw(statement(
                format!(
                    "SELECT {SLAB_COLUMNS}, key_version FROM scope_vcs_slabs
              WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3 FOR UPDATE"
                ),
                identity(source),
            ))
            .await?;
        if let Some(row) = current.as_ref()
            && (row.try_get::<String>("", "incarnation_id")? != source.incarnation_id
                || row.try_get::<String>("", "object_key")? != source.object_key
                || row.try_get::<i64>("", "compressed_bytes")? as u64 != source.compressed_bytes
                || row.try_get::<i16>("", "key_version")? as u32 != job.source_version)
        {
            halt(&tx, job).await?;
            tx.commit().await?;
            return Err(PostgresError::conflict(
                "source slab identity changed during replacement",
            ));
        }
        if current.is_none() || members(&tx, source).await? != job.objects {
            tx.execute_raw(statement(
                "UPDATE scope_vcs_slab_maintenance SET next_run_at = now()
                 WHERE repo_id = $1 AND incarnation_id = $2 AND attempt = $3",
                vec![
                    source.repo_id.as_str().into(),
                    source.incarnation_id.as_str().into(),
                    job.attempt.into(),
                ],
            ))
            .await?;
            tx.commit().await?;
            return Err(PostgresError::conflict(
                "source slab membership changed, retry replacement",
            ));
        }
        let written = replacement.map_or(0, |write| write.compressed_bytes);
        let progressed = tx
            .execute_raw(statement(
                "UPDATE scope_vcs_slab_maintenance
             SET next_run_at = now(), cursor_zone = $4, cursor_slab = $5, replaced = replaced + $6,
                 bytes_read = bytes_read + $7, bytes_written = bytes_written + $8
             WHERE repo_id = $1 AND incarnation_id = $2 AND attempt = $3 AND halted_on IS NULL
               AND (CASE WHEN $9 THEN target_key_version = $10 ELSE repack END)",
                vec![
                    source.repo_id.as_str().into(),
                    source.incarnation_id.as_str().into(),
                    job.attempt.into(),
                    source.zone.as_str().into(),
                    source.slab_id.as_str().into(),
                    i64::from(replacement.is_some()).into(),
                    u64_to_i64(source.compressed_bytes, "source slab size")?.into(),
                    u64_to_i64(written, "replacement size")?.into(),
                    (job.source_version != job.target_version).into(),
                    (job.target_version as i16).into(),
                ],
            ))
            .await?;
        if progressed.rows_affected() == 0 {
            return Err(PostgresError::conflict(
                "slab replacement lease or policy changed",
            ));
        }
        match replacement {
            Some(write) => swap(&tx, job, write).await?,
            None => {
                let mut values = identity(source);
                values.push((job.objects.len() as i64).into());
                tx.execute_raw(statement(
                    "UPDATE scope_vcs_slabs SET checked_objects = $4
                     WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3",
                    values,
                ))
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn halt(db: &impl ConnectionTrait, job: &NativeSlabReplacement) -> Result<(), PostgresError> {
    let source = &job.source;
    db.execute_raw(statement(
        "UPDATE scope_vcs_slab_maintenance SET halted_on = $3
             WHERE repo_id = $1 AND incarnation_id = $2 AND attempt = $4
               AND (cursor_zone, cursor_slab) <> ($5, $6)",
        vec![
            source.repo_id.as_str().into(),
            source.incarnation_id.as_str().into(),
            source.object_key.as_str().into(),
            job.attempt.into(),
            source.zone.as_str().into(),
            source.slab_id.as_str().into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn swap(
    tx: &DatabaseTransaction,
    job: &NativeSlabReplacement,
    write: &NativeSlabWrite,
) -> Result<(), PostgresError> {
    let source = &job.source;
    if write.zone != source.zone
        || write.key_version != job.target_version
        || write.slab_id == source.slab_id
        || write.object_key
            != slab_storage_key(
                &source.repo_id,
                &source.incarnation_id,
                &source.zone,
                &write.slab_id,
            )
    {
        return Err(PostgresError::invalid_input("invalid slab replacement"));
    }
    clear_pending_slabs(tx, std::slice::from_ref(&write.object_key)).await?;
    let mut values = identity(source);
    values.extend([
        Value::from(write.slab_id.as_str()),
        write.object_key.as_str().into(),
        (write.key_version as i16).into(),
        u64_to_i64(write.compressed_bytes, "slab size")?.into(),
        (job.objects.len() as i64).into(),
    ]);
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_slabs (
           repo_id, incarnation_id, zone_id, slab_id, object_key, key_version,
           min_seq, max_seq, compressed_bytes, created_at_unix, checked_objects
         )
         SELECT repo_id, incarnation_id, zone_id, $4, $5, $6, min_seq, max_seq, $7,
                EXTRACT(EPOCH FROM clock_timestamp())::bigint, $8
         FROM scope_vcs_slabs WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3",
        values,
    ))
    .await?;
    let mut values = identity(source);
    values.push(write.slab_id.as_str().into());
    let moved = tx
        .execute_raw(statement(
            "UPDATE scope_vcs_objects SET slab_id = $4
         WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3",
            values,
        ))
        .await?;
    if moved.rows_affected() != job.objects.len() as u64 {
        return Err(PostgresError::conflict(
            "slab membership changed during replacement",
        ));
    }
    let mut values = identity(source);
    values.push(
        job.objects
            .keys()
            .map(ObjectId::to_hex)
            .collect::<Vec<_>>()
            .into(),
    );
    tx.execute_raw(statement(
        "WITH retired AS (
           DELETE FROM scope_vcs_slabs WHERE repo_id = $1 AND zone_id = $2 AND slab_id = $3
           RETURNING repo_id, incarnation_id, zone_id, slab_id, object_key, key_version,
                     min_seq, max_seq, compressed_bytes, created_at_unix
         )
         INSERT INTO scope_vcs_retired_slabs (
            repo_id, incarnation_id, zone_id, slab_id, object_key, key_version,
            min_seq, max_seq, compressed_bytes, created_at_unix, object_ids
         ) SELECT retired.*, $4 FROM retired",
        values,
    ))
    .await?;
    Ok(())
}
