use super::{
    CompletedRequestAttachmentDerivative,
    access::cleanup_tombstone_exists,
    budget::{lock_media_budget, media_usage, storage_limit},
    locks::lock_attachment,
    persistence::{attachment_by_id, enum_string, insert_manifest},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::requests::attachments::{
    RequestAttachment, RequestMediaChunk, RequestMediaObject,
};
use sea_orm::ConnectionTrait;

async fn lock_live_job<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
    lease_token: &str,
    lease_generation: u64,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    Ok(conn
        .pg_one(
            "SELECT * FROM scope_request_media_processing_jobs
         WHERE attachment_id = $1 AND state = 'Leased' AND lease_token = $2
           AND lease_generation = $3 AND lease_expires_at_unix > $4
         FOR UPDATE",
            [
                attachment_id.into(),
                lease_token.into(),
                lease_generation
                    .to_i64("processing lease generation")?
                    .into(),
                now_unix.to_i64("processing lease operation time")?.into(),
            ],
        )
        .await?
        .is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BudgetLock {
    Skip,
    Acquire,
}

pub(super) async fn lock_lease_attachment(
    conn: &sea_orm::DatabaseTransaction,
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
    if !lock_live_job(conn, attachment_id, lease_token, lease_generation, now_unix).await?
        || cleanup_tombstone_exists(conn, attachment_id).await?
    {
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
