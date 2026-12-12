use super::super::processing_support::{lease_counters, next_lease_counters, stored_state};
use super::TOMBSTONE_RECONCILIATION_SECONDS;
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::requests::attachments::{
    REQUEST_MEDIA_LATE_WRITE_GRACE_SECONDS, RequestAttachmentCleanupLease, RequestAttachmentState,
};
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};

const RECONCILIATION_BATCH_SIZE: i64 = 256;

pub(super) async fn all_attachment_object_keys<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Vec<String>, PostgresError> {
    let rows = conn
        .pg_all(
            "SELECT object_key FROM scope_request_media_upload_parts WHERE attachment_id = $1
             UNION SELECT object_key FROM scope_request_media_abandoned_objects
                   WHERE attachment_id = $1
             UNION SELECT chunk.object_key FROM scope_request_media_manifest_chunks chunk
                   JOIN scope_request_media_manifests manifest ON manifest.id = chunk.manifest_id
                   WHERE manifest.attachment_id = $1
             UNION SELECT object_key FROM scope_request_media_processing_objects
                   WHERE attachment_id = $1
             ORDER BY object_key",
            [attachment_id.into()],
        )
        .await?;
    rows.into_iter()
        .map(|row| row.col::<String>("object_key"))
        .collect()
}

pub(super) async fn orphan_object_keys<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Vec<String>, PostgresError> {
    let rows = conn
        .pg_all(
            "SELECT object_key FROM scope_request_media_abandoned_objects
             WHERE attachment_id = $1 AND deleted_at_unix IS NULL
             UNION SELECT object_key FROM scope_request_media_processing_objects
             WHERE attachment_id = $1 AND state = 'Orphaned'
             ORDER BY object_key",
            [attachment_id.into()],
        )
        .await?;
    rows.into_iter()
        .map(|row| row.col::<String>("object_key"))
        .collect()
}

pub(super) async fn mark_all_inventory_deleted<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let now = now_unix.to_i64("inventory deletion time")?;
    conn.pg_exec(
        "UPDATE scope_request_media_abandoned_objects SET deleted_at_unix = $2
         WHERE attachment_id = $1",
        [attachment_id.into(), now.into()],
    )
    .await?;
    conn.pg_run(
        "UPDATE scope_request_media_processing_objects
         SET state = 'Deleted', updated_at_unix = $2 WHERE attachment_id = $1",
        [attachment_id.into(), now.into()],
    )
    .await
}

pub(super) async fn mark_orphan_inventory_deleted<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    deleted_keys: &[String],
    now_unix: u64,
) -> Result<(), PostgresError> {
    let now = now_unix.to_i64("orphan deletion time")?;
    let deleted_keys = serde_json::to_value(deleted_keys).map_err(PostgresError::internal)?;
    conn.pg_exec(
        "UPDATE scope_request_media_abandoned_objects SET deleted_at_unix = $2
         WHERE attachment_id = $1 AND deleted_at_unix IS NULL
           AND object_key IN (SELECT jsonb_array_elements_text($3::jsonb))",
        [
            attachment_id.into(),
            now.into(),
            deleted_keys.clone().into(),
        ],
    )
    .await?;
    conn.pg_run(
        "UPDATE scope_request_media_processing_objects
         SET state = 'Deleted', updated_at_unix = $2
         WHERE attachment_id = $1 AND state = 'Orphaned'
           AND object_key IN (SELECT jsonb_array_elements_text($3::jsonb))",
        [attachment_id.into(), now.into(), deleted_keys.into()],
    )
    .await
}

pub(super) async fn reconcile_completed_inventories<C: ConnectionTrait>(
    conn: &C,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let cutoff = now_unix.saturating_sub(TOMBSTONE_RECONCILIATION_SECONDS);
    let now = now_unix.to_i64("inventory reconciliation time")?;
    let cutoff = cutoff.to_i64("inventory reconciliation cutoff")?;
    conn.pg_exec(
        "WITH due AS (
            SELECT attachment_id FROM scope_request_media_cleanup_jobs
            WHERE state = 'Completed' AND completed_at_unix <= $2
              AND reconciled_at_unix IS NULL
            ORDER BY completed_at_unix, attachment_id
            FOR UPDATE SKIP LOCKED LIMIT $3
         )
         UPDATE scope_request_media_cleanup_jobs cleanup
         SET state = 'Queued', available_at_unix = $1, completed_at_unix = NULL,
             reconciled_at_unix = $1, updated_at_unix = $1
         FROM due WHERE cleanup.attachment_id = due.attachment_id",
        [now.into(), cutoff.into(), RECONCILIATION_BATCH_SIZE.into()],
    )
    .await?;
    conn.pg_exec(
        "WITH due AS (
            SELECT abandoned.object_key
            FROM scope_request_media_abandoned_objects abandoned
            WHERE abandoned.deleted_at_unix IS NOT NULL
              AND abandoned.deleted_at_unix <= $2
              AND abandoned.reconciled_at_unix IS NULL
              AND NOT EXISTS (
                    SELECT 1 FROM scope_request_media_cleanup_jobs cleanup
                    WHERE cleanup.attachment_id = abandoned.attachment_id
            )
            ORDER BY abandoned.deleted_at_unix, abandoned.object_key
            FOR UPDATE OF abandoned SKIP LOCKED LIMIT $3
         )
         UPDATE scope_request_media_abandoned_objects abandoned
         SET deleted_at_unix = NULL, reconciled_at_unix = $1
         FROM due WHERE abandoned.object_key = due.object_key",
        [now.into(), cutoff.into(), RECONCILIATION_BATCH_SIZE.into()],
    )
    .await?;
    conn.pg_run(
        "WITH due AS (
            SELECT object.object_key
            FROM scope_request_media_processing_objects object
            WHERE object.state = 'Deleted' AND object.updated_at_unix <= $2
              AND object.manifest_id IS NULL
              AND object.reconciled_at_unix IS NULL
              AND NOT EXISTS (
                    SELECT 1 FROM scope_request_media_cleanup_jobs cleanup
                    WHERE cleanup.attachment_id = object.attachment_id
            )
            ORDER BY object.updated_at_unix, object.object_key
            FOR UPDATE OF object SKIP LOCKED LIMIT $3
         )
         UPDATE scope_request_media_processing_objects object
         SET state = 'Orphaned', reconciled_at_unix = $1, updated_at_unix = $1
         FROM due WHERE object.object_key = due.object_key",
        [now.into(), cutoff.into(), RECONCILIATION_BATCH_SIZE.into()],
    )
    .await
}

pub(super) async fn cleanup_available_at<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    now_unix: u64,
) -> Result<u64, PostgresError> {
    let max_expiry = conn
        .pg_one(
            "SELECT MAX(active.expires_at_unix) AS expires
             FROM (
                SELECT write_expires_at_unix AS expires_at_unix
                FROM scope_request_media_upload_parts
                WHERE attachment_id = $1 AND state = 'Pending'
                UNION ALL
                SELECT lease_expires_at_unix AS expires_at_unix
                FROM scope_request_media_processing_jobs
                WHERE attachment_id = $1 AND state = 'Leased'
             ) active",
            [attachment_id.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("upload write lease query missing"))?
        .opt_u64("expires", "media write lease expiry")?;
    Ok(max_expiry
        .and_then(|expiry| expiry.checked_add(REQUEST_MEDIA_LATE_WRITE_GRACE_SECONDS))
        .map_or(now_unix, |expiry| expiry.max(now_unix)))
}

pub(super) async fn attachment_cleanup_is_due<C: ConnectionTrait>(
    conn: &C,
    row: &QueryResult,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let attachment_id = row.col::<String>("id")?;
    if stored_state::<RequestAttachmentState>(row)? == RequestAttachmentState::Prepared {
        return Ok(row.u64("upload_expires_at_unix", "upload expiry")? <= now_unix);
    }
    let expiry = row.opt_u64("unbound_expires_at_unix", "unbound attachment expiry")?;
    if expiry.is_none_or(|expiry| expiry > now_unix) {
        return Ok(false);
    }
    Ok(conn
        .pg_one(
            "SELECT 1 AS present FROM scope_request_media_bindings
             WHERE attachment_id = $1 LIMIT 1",
            [attachment_id.into()],
        )
        .await?
        .is_none())
}

pub(super) async fn cancel_processing_and_orphan_outputs<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let now = now_unix.to_i64("attachment tombstone time")?;
    conn.pg_exec(
        "UPDATE scope_request_media_processing_jobs
         SET state = 'Canceled', lease_token = NULL, lease_expires_at_unix = NULL,
             updated_at_unix = $2 WHERE attachment_id = $1 AND state <> 'Completed'",
        [attachment_id.into(), now.into()],
    )
    .await?;
    conn.pg_run(
        "UPDATE scope_request_media_processing_objects
         SET state = 'Orphaned', updated_at_unix = $2
         WHERE attachment_id = $1 AND state = 'Pending'",
        [attachment_id.into(), now.into()],
    )
    .await
}

pub(super) async fn claim_orphan_objects(
    db: &sea_orm::DatabaseConnection,
    lease_token: &str,
    now_unix: u64,
    lease_expires_at_unix: u64,
) -> Result<Option<RequestAttachmentCleanupLease>, PostgresError> {
    loop {
        match try_claim_orphan_objects(db, lease_token, now_unix, lease_expires_at_unix).await? {
            OrphanClaim::Claimed(lease) => return Ok(Some(lease)),
            OrphanClaim::Empty => return Ok(None),
            OrphanClaim::Contended => {}
        }
    }
}

enum OrphanClaim {
    Claimed(RequestAttachmentCleanupLease),
    Contended,
    Empty,
}

async fn try_claim_orphan_objects(
    db: &sea_orm::DatabaseConnection,
    lease_token: &str,
    now_unix: u64,
    lease_expires_at_unix: u64,
) -> Result<OrphanClaim, PostgresError> {
    let tx = db.begin().await?;
    let candidate = tx
        .pg_one(
            "SELECT attachment.id
             FROM scope_request_media_attachments attachment
             WHERE NOT EXISTS (
                    SELECT 1 FROM scope_request_media_cleanup_jobs cleanup
                    WHERE cleanup.attachment_id = attachment.id
               ) AND NOT EXISTS (
                    SELECT 1 FROM scope_request_media_orphan_cleanup_leases lease
                    WHERE lease.attachment_id = attachment.id
                      AND lease.lease_expires_at_unix > $1
               ) AND (
                    EXISTS (SELECT 1 FROM scope_request_media_processing_objects object
                            WHERE object.attachment_id = attachment.id AND object.state = 'Orphaned')
                    OR EXISTS (SELECT 1 FROM scope_request_media_abandoned_objects object
                               WHERE object.attachment_id = attachment.id AND object.deleted_at_unix IS NULL)
               )
             ORDER BY attachment.id FOR UPDATE OF attachment SKIP LOCKED LIMIT 1",
            [now_unix.to_i64("orphan cleanup claim time")?.into()],
        )
        .await?;
    let Some(candidate) = candidate else {
        tx.commit().await?;
        return Ok(OrphanClaim::Empty);
    };
    let attachment_id = candidate.col::<String>("id")?;
    let existing = tx
        .pg_one(
            "SELECT * FROM scope_request_media_orphan_cleanup_leases
             WHERE attachment_id = $1 FOR UPDATE",
            [attachment_id.clone().into()],
        )
        .await?;
    let (generation, attempt) = if let Some(existing) = existing {
        if existing.u64("lease_expires_at_unix", "cleanup lease expiry")? > now_unix {
            tx.commit().await?;
            return Ok(OrphanClaim::Contended);
        }
        next_lease_counters(lease_counters(&existing, "cleanup")?, "cleanup")?
    } else {
        (1, 1)
    };
    tx.pg_exec(
        "INSERT INTO scope_request_media_orphan_cleanup_leases (
            attachment_id, lease_token, lease_generation, lease_expires_at_unix,
            attempt, updated_at_unix
         ) VALUES ($1,$2,$3,$4,$5,$6)
         ON CONFLICT (attachment_id) DO UPDATE SET
            lease_token = EXCLUDED.lease_token,
            lease_generation = EXCLUDED.lease_generation,
            lease_expires_at_unix = EXCLUDED.lease_expires_at_unix,
            attempt = EXCLUDED.attempt,
            updated_at_unix = EXCLUDED.updated_at_unix",
        [
            attachment_id.clone().into(),
            lease_token.into(),
            generation.to_i64("cleanup generation")?.into(),
            lease_expires_at_unix.to_i64("cleanup expiry")?.into(),
            attempt.to_i32("cleanup attempt")?.into(),
            now_unix.to_i64("cleanup claim time")?.into(),
        ],
    )
    .await?;
    let object_keys = orphan_object_keys(&tx, &attachment_id).await?;
    tx.commit().await?;
    Ok(OrphanClaim::Claimed(RequestAttachmentCleanupLease {
        attachment_id,
        object_keys,
        lease_token: lease_token.to_string(),
        lease_generation: generation,
        attempt,
    }))
}
