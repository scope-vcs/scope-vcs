use super::{
    CompletedRequestAttachmentDerivative,
    access::cleanup_tombstone_exists,
    persistence::{attachment_by_id, enum_string, insert_manifest, lock_attachment},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::requests::attachments::{
    RequestAttachment, RequestAttachmentLimits, RequestMediaChunk, RequestMediaObject,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, TransactionTrait, Value,
};
use serde::{Deserialize, de::DeserializeOwned};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(super) enum UploadPartState {
    Pending,
    Stored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(super) enum ProcessingJobState {
    Queued,
    Leased,
    Completed,
    Canceled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(super) enum ProcessingObjectState {
    Pending,
    Adopted,
    Orphaned,
    Deleted,
}

pub(super) fn stored_state<T: DeserializeOwned>(row: &QueryResult) -> Result<T, PostgresError> {
    row.enum_col("state")
}

pub(super) fn lease_counters(row: &QueryResult, kind: &str) -> Result<(u64, u32), PostgresError> {
    Ok((
        row.u64("lease_generation", &format!("{kind} lease generation"))?,
        row.col::<i32>("attempt")?
            .to_u32(&format!("{kind} attempt"))?,
    ))
}

pub(super) fn next_lease_counters(
    (generation, attempt): (u64, u32),
    kind: &str,
) -> Result<(u64, u32), PostgresError> {
    Ok((
        generation.checked_add(1).ok_or_else(|| {
            PostgresError::internal_message(format!("{kind} lease generation overflow"))
        })?,
        attempt
            .checked_add(1)
            .ok_or_else(|| PostgresError::internal_message(format!("{kind} attempt overflow")))?,
    ))
}

pub(super) struct MediaUsage {
    pub request_source_bytes: u64,
    pub repository_bytes: u64,
}

pub(super) fn storage_limit() -> u64 {
    RequestAttachmentLimits::default().max_repository_storage_bytes
}

pub(super) async fn media_usage<C: ConnectionTrait>(
    conn: &C,
    repository_id: &str,
    request_id: Option<&str>,
    exclude_attachment_id: Option<&str>,
) -> Result<MediaUsage, PostgresError> {
    let row = conn.pg_one(
        "SELECT COALESCE(SUM(reserved_source_bytes) FILTER (WHERE request_id = $2), 0)::bigint AS source_bytes,
                COALESCE(SUM(reserved_source_bytes + COALESCE(actual_derivative_bytes, reserved_derivative_bytes)), 0)::bigint AS total_bytes
         FROM scope_request_media_attachments
         WHERE repository_id = $1 AND budget_released_at_unix IS NULL
           AND ($3::text IS NULL OR id <> $3)",
        [
            repository_id.into(),
            request_id.map(str::to_owned).into(),
            exclude_attachment_id.map(str::to_owned).into(),
        ],
    )
    .await?
    .ok_or_else(|| PostgresError::internal_message("attachment usage missing"))?;
    Ok(MediaUsage {
        request_source_bytes: row.u64("source_bytes", "media source usage")?,
        repository_bytes: row.u64("total_bytes", "media repository usage")?,
    })
}

pub(super) async fn lock_media_budget<C: ConnectionTrait>(
    conn: &C,
    repository_id: &str,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "SELECT pg_advisory_xact_lock(hashtextextended('scope:request-media-budget:' || $1, 0))",
        [repository_id.into()],
    )
    .await
}

pub(super) const LIVE_PROCESSING_LEASE: &str = "job.attachment_id = $1 AND job.state = 'Leased'
       AND job.lease_token = $2 AND job.lease_generation = $3
       AND job.lease_expires_at_unix > $4";

pub(super) const WITHOUT_CLEANUP_JOB: &str = "NOT EXISTS (
        SELECT 1 FROM scope_request_media_cleanup_jobs cleanup
        WHERE cleanup.attachment_id = job.attachment_id
   )";

pub(super) fn live_lease_values(
    attachment_id: &str,
    lease_token: &str,
    lease_generation: u64,
    now_unix: u64,
    now_label: &str,
) -> Result<Vec<Value>, PostgresError> {
    Ok(vec![
        attachment_id.into(),
        lease_token.into(),
        lease_generation
            .to_i64("processing lease generation")?
            .into(),
        now_unix.to_i64(now_label)?.into(),
    ])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BudgetLock {
    Skip,
    Acquire,
}

pub(super) async fn begin_lease(
    db: &DatabaseConnection,
    attachment_id: &str,
    lease_token: &str,
    lease_generation: u64,
    now_unix: u64,
    budget: BudgetLock,
) -> Result<Option<(DatabaseTransaction, RequestAttachment)>, PostgresError> {
    let tx = db.begin().await?;
    match lock_lease_attachment(
        &tx,
        attachment_id,
        lease_token,
        lease_generation,
        now_unix,
        budget,
    )
    .await?
    {
        Some(attachment) => Ok(Some((tx, attachment))),
        None => {
            tx.commit().await?;
            Ok(None)
        }
    }
}

async fn lock_lease_attachment(
    conn: &DatabaseTransaction,
    attachment_id: &str,
    lease_token: &str,
    lease_generation: u64,
    now_unix: u64,
    budget: BudgetLock,
) -> Result<Option<RequestAttachment>, PostgresError> {
    let Some(observed) = attachment_by_id(conn, attachment_id).await? else {
        return Ok(None);
    };
    lock_repository(conn, &observed.repository_id, RepositoryLock::Work).await?;
    if budget == BudgetLock::Acquire {
        lock_media_budget(conn, &observed.repository_id).await?;
    }
    let live_job = conn
        .pg_one(
            format!(
                "SELECT * FROM scope_request_media_processing_jobs job
                 WHERE {LIVE_PROCESSING_LEASE} FOR UPDATE"
            ),
            live_lease_values(
                attachment_id,
                lease_token,
                lease_generation,
                now_unix,
                "processing lease operation time",
            )?,
        )
        .await?
        .is_some();
    if !live_job || cleanup_tombstone_exists(conn, attachment_id).await? {
        return Ok(None);
    }
    let attachment = lock_attachment(conn, attachment_id).await?;
    if attachment.repository_id != observed.repository_id {
        return Ok(None);
    }
    let repository_exists = conn
        .pg_one(
            "SELECT 1 AS present FROM scope_repositories WHERE id = $1",
            [attachment.repository_id.clone().into()],
        )
        .await?
        .is_some();
    Ok(repository_exists.then_some(attachment))
}

pub(super) async fn orphan_pending_objects<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    lease_generation: u64,
    now_unix: u64,
    now_label: &str,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "UPDATE scope_request_media_processing_objects
         SET state = 'Orphaned', updated_at_unix = $3
         WHERE attachment_id = $1 AND lease_generation = $2 AND state = 'Pending'",
        [
            attachment_id.into(),
            lease_generation
                .to_i64("processing lease generation")?
                .into(),
            now_unix.to_i64(now_label)?.into(),
        ],
    )
    .await
}

pub(super) async fn save_attachment<C: ConnectionTrait>(
    conn: &C,
    attachment: &RequestAttachment,
    actual_derivative_bytes: Option<u64>,
) -> Result<(), PostgresError> {
    let image = attachment.image.as_ref();
    let video = attachment.video.as_ref();
    conn.pg_run(
        "UPDATE scope_request_media_attachments
         SET state = $2, failure_json = $3, detected_media_type = $4,
             original_validated_at_unix = $5, image_width = $6, image_height = $7,
             video_width = $8, video_height = $9, video_duration_millis = $10,
             actual_derivative_bytes = COALESCE($11, actual_derivative_bytes),
             updated_at_unix = $12
         WHERE id = $1",
        [
            attachment.id.clone().into(),
            enum_string(attachment.state)?.into(),
            attachment
                .failure
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(PostgresError::internal)?
                .into(),
            attachment.detected_media_type.clone().into(),
            attachment
                .original_validated_at_unix
                .to_i64("original validation time")?
                .into(),
            image
                .map(|image| image.width.to_i32("image width"))
                .transpose()?
                .into(),
            image
                .map(|image| image.height.to_i32("image height"))
                .transpose()?
                .into(),
            video
                .map(|video| video.width.to_i32("video width"))
                .transpose()?
                .into(),
            video
                .map(|video| video.height.to_i32("video height"))
                .transpose()?
                .into(),
            video
                .map(|video| video.duration_millis.to_i64("video duration"))
                .transpose()?
                .into(),
            actual_derivative_bytes
                .to_i64("derivative byte count")?
                .into(),
            attachment
                .updated_at_unix
                .to_i64("attachment update time")?
                .into(),
        ],
    )
    .await
}

pub(super) fn derivative_object(
    value: &CompletedRequestAttachmentDerivative,
) -> RequestMediaObject {
    RequestMediaObject {
        media_type: value.derivative.media_type.clone(),
        plaintext_bytes: value.derivative.object.size_bytes,
        sha256: value.derivative.object.sha256.clone(),
        chunks: value.chunks.clone(),
    }
}

pub(super) async fn ensure_manifest_keys_reserved<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    lease_generation: u64,
    chunks: &[RequestMediaChunk],
) -> Result<(), PostgresError> {
    for chunk in chunks {
        let reserved = conn
            .pg_one(
                "SELECT 1 AS present FROM scope_request_media_processing_objects
                 WHERE object_key = $1 AND attachment_id = $2
                   AND lease_generation = $3 AND state = 'Pending'
                 FOR UPDATE",
                [
                    chunk.object_key.clone().into(),
                    attachment_id.into(),
                    lease_generation
                        .to_i64("processing lease generation")?
                        .into(),
                ],
            )
            .await?
            .is_some();
        if !reserved {
            return Err(PostgresError::conflict(
                "media manifest contains an unreserved processing object",
            ));
        }
    }
    Ok(())
}

pub(super) async fn insert_derivative<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    value: &CompletedRequestAttachmentDerivative,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let derivative = &value.derivative;
    insert_manifest(
        conn,
        &derivative.object.object_key,
        attachment_id,
        Some(&derivative.id),
        &derivative_object(value),
        now_unix,
    )
    .await?;
    conn.pg_run(
        "INSERT INTO scope_request_media_derivatives (
            id, attachment_id, manifest_id, kind, media_type, size_bytes,
            sha256, width, height, duration_millis, created_at_unix
         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        [
            derivative.id.clone().into(),
            attachment_id.into(),
            derivative.object.object_key.clone().into(),
            enum_string(derivative.kind)?.into(),
            derivative.media_type.clone().into(),
            derivative
                .object
                .size_bytes
                .to_i64("derivative size")?
                .into(),
            derivative.object.sha256.clone().into(),
            derivative.width.to_i32("derivative width")?.into(),
            derivative.height.to_i32("derivative height")?.into(),
            derivative
                .duration_millis
                .to_i64("derivative duration")?
                .into(),
            now_unix.to_i64("derivative creation time")?.into(),
        ],
    )
    .await
}

pub(super) async fn adopt_manifest_keys<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    lease_generation: u64,
    manifest_id: &str,
    chunks: &[RequestMediaChunk],
    now_unix: u64,
) -> Result<(), PostgresError> {
    for chunk in chunks {
        let result = conn
            .pg_exec(
                "UPDATE scope_request_media_processing_objects
                 SET state = 'Adopted', manifest_id = $4, updated_at_unix = $5
                 WHERE object_key = $1 AND attachment_id = $2
                   AND lease_generation = $3 AND state = 'Pending'",
                [
                    chunk.object_key.clone().into(),
                    attachment_id.into(),
                    lease_generation
                        .to_i64("processing lease generation")?
                        .into(),
                    manifest_id.into(),
                    now_unix.to_i64("processing object adoption time")?.into(),
                ],
            )
            .await?;
        if result.rows_affected() != 1 {
            return Err(PostgresError::conflict(
                "processing object reservation changed before completion",
            ));
        }
    }
    Ok(())
}

pub(super) async fn ensure_derivative_budget<C: ConnectionTrait>(
    conn: &C,
    attachment: &RequestAttachment,
    actual_derivative_bytes: u64,
) -> Result<(), PostgresError> {
    let other_bytes = media_usage(conn, &attachment.repository_id, None, Some(&attachment.id))
        .await?
        .repository_bytes;
    let total = other_bytes
        .checked_add(attachment.size_bytes)
        .and_then(|value| value.checked_add(actual_derivative_bytes))
        .ok_or_else(|| PostgresError::resource_exhausted("attachment storage budget overflow"))?;
    if total > storage_limit() {
        return Err(PostgresError::resource_exhausted(
            "repository attachment storage budget exceeded",
        ));
    }
    Ok(())
}

pub(super) async fn complete_job<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "UPDATE scope_request_media_processing_jobs
         SET state = 'Completed', lease_token = NULL, lease_expires_at_unix = NULL,
             updated_at_unix = $2 WHERE attachment_id = $1",
        [
            attachment_id.into(),
            now_unix.to_i64("processing completion time")?.into(),
        ],
    )
    .await
}
