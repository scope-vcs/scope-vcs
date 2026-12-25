use crate::db::entities::decode_enum;
pub(super) use crate::db::entities::encode_enum as enum_string;
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::requests::attachments::{
    RequestAttachment, RequestAttachmentBinding, RequestAttachmentBindingTarget,
    RequestAttachmentDerivative, RequestAttachmentDerivativeKind, RequestAttachmentFailure,
    RequestAttachmentImageMetadata, RequestAttachmentKind, RequestAttachmentState,
    RequestAttachmentStoredObject, RequestAttachmentTarget, RequestAttachmentVideoMetadata,
    RequestMediaChunk, RequestMediaObject,
};
use sea_orm::{ConnectionTrait, FromQueryResult, QueryResult};
use std::collections::BTreeMap;

#[derive(FromQueryResult)]
struct AttachmentRow {
    id: String,
    repository_id: String,
    request_id: String,
    uploader_user_id: String,
    upload_id: String,
    operation_id: String,
    target_json: serde_json::Value,
    filename: String,
    declared_media_type: String,
    detected_media_type: Option<String>,
    kind: String,
    size_bytes: i64,
    sha256: String,
    state: String,
    original_manifest_id: Option<String>,
    original_size_bytes: Option<i64>,
    original_sha256: Option<String>,
    original_validated_at_unix: Option<i64>,
    failure_json: Option<serde_json::Value>,
    image_width: Option<i32>,
    image_height: Option<i32>,
    video_width: Option<i32>,
    video_height: Option<i32>,
    video_duration_millis: Option<i64>,
    created_at_unix: i64,
    updated_at_unix: i64,
    upload_expires_at_unix: i64,
}

#[derive(FromQueryResult, serde::Deserialize)]
struct DerivativeRow {
    id: String,
    attachment_id: String,
    kind: String,
    media_type: String,
    manifest_id: String,
    size_bytes: i64,
    sha256: String,
    width: Option<i32>,
    height: Option<i32>,
    duration_millis: Option<i64>,
}

#[derive(FromQueryResult)]
struct ManifestChunkRow {
    media_type: String,
    size_bytes: i64,
    sha256: String,
    chunk_index: Option<i32>,
    object_key: Option<String>,
    plaintext_offset: Option<i64>,
    plaintext_size_bytes: Option<i64>,
    chunk_sha256: Option<String>,
}

#[derive(FromQueryResult, serde::Deserialize)]
struct BindingRow {
    attachment_id: String,
    request_id: String,
    target_kind: String,
    discussion_id: Option<String>,
    reply_id: Option<String>,
}

const ATTACHMENT_COLUMNS: &str = "attachment.*, original.size_bytes AS original_size_bytes,
     original.sha256 AS original_sha256";
const ATTACHMENTS_WITH_ORIGINAL: &str = "scope_request_media_attachments attachment
     LEFT JOIN scope_request_media_manifests original ON original.id = attachment.original_manifest_id";
const WITHOUT_CLEANUP_JOB: &str = "NOT EXISTS (
     SELECT 1 FROM scope_request_media_cleanup_jobs cleanup WHERE cleanup.attachment_id = attachment.id
 )";

pub(super) async fn attachment_by_id<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Option<RequestAttachment>, PostgresError> {
    let Some(row) = conn
        .pg_one(
            format!(
                "SELECT {ATTACHMENT_COLUMNS} FROM {ATTACHMENTS_WITH_ORIGINAL} WHERE attachment.id = $1"
            ),
            [attachment_id.into()],
        )
        .await?
    else {
        return Ok(None);
    };
    let row = AttachmentRow::from_query_result(&row, "")?;
    let derivatives = derivatives_for_attachment(conn, &row.id).await?;
    Ok(Some(attachment_from_row(row, derivatives)?))
}

pub(super) async fn live_attachment_with_bindings<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Option<(RequestAttachment, Vec<RequestAttachmentBinding>)>, PostgresError> {
    conn.pg_one(
        live_attachments_sql("attachment.id = $1"),
        [attachment_id.into()],
    )
    .await?
    .map(|row| attachment_with_bindings(&row))
    .transpose()
}

pub(super) async fn live_attachments_with_bindings<C: ConnectionTrait>(
    conn: &C,
    attachment_ids: Vec<String>,
) -> Result<Vec<(RequestAttachment, Vec<RequestAttachmentBinding>)>, PostgresError> {
    conn.pg_all(
        live_attachments_sql("attachment.id = ANY($1::text[])"),
        [attachment_ids.into()],
    )
    .await?
    .iter()
    .map(attachment_with_bindings)
    .collect()
}

fn live_attachments_sql(selected: &str) -> String {
    format!(
        "SELECT {ATTACHMENT_COLUMNS},
                 COALESCE((
                     SELECT json_agg(derivative ORDER BY derivative.id)
                     FROM scope_request_media_derivatives derivative
                     WHERE derivative.attachment_id = attachment.id
                 ), '[]'::json) AS derivatives_json,
                 COALESCE((
                     SELECT json_agg(binding ORDER BY binding.target_key)
                     FROM scope_request_media_bindings binding
                     WHERE binding.attachment_id = attachment.id
                 ), '[]'::json) AS bindings_json
             FROM {ATTACHMENTS_WITH_ORIGINAL}
             WHERE {selected} AND {WITHOUT_CLEANUP_JOB}"
    )
}

fn attachment_with_bindings(
    row: &QueryResult,
) -> Result<(RequestAttachment, Vec<RequestAttachmentBinding>), PostgresError> {
    let derivatives = row
        .json::<Vec<DerivativeRow>>("derivatives_json")?
        .into_iter()
        .map(derivative_from_row)
        .collect::<Result<_, _>>()?;
    let bindings = row
        .json::<Vec<BindingRow>>("bindings_json")?
        .into_iter()
        .map(binding_from)
        .collect::<Result<_, _>>()?;
    let attachment = attachment_from_row(AttachmentRow::from_query_result(row, "")?, derivatives)?;
    Ok((attachment, bindings))
}

pub(super) async fn attachments_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestAttachment>, PostgresError> {
    let rows = conn
        .pg_all(
            format!(
                "SELECT {ATTACHMENT_COLUMNS} FROM {ATTACHMENTS_WITH_ORIGINAL}
         WHERE attachment.request_id = $1 AND {WITHOUT_CLEANUP_JOB}
         ORDER BY attachment.created_at_unix, attachment.id"
            ),
            [request_id.into()],
        )
        .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut derivatives: BTreeMap<String, Vec<RequestAttachmentDerivative>> = BTreeMap::new();
    for row in conn
        .pg_model_all::<DerivativeRow>(
            format!(
                "SELECT derivative.* FROM scope_request_media_derivatives derivative
         JOIN scope_request_media_attachments attachment ON attachment.id = derivative.attachment_id
         WHERE attachment.request_id = $1 AND {WITHOUT_CLEANUP_JOB} ORDER BY derivative.id"
            ),
            [request_id.into()],
        )
        .await?
    {
        derivatives
            .entry(row.attachment_id.clone())
            .or_default()
            .push(derivative_from_row(row)?);
    }
    rows.into_iter()
        .map(|row| {
            let row = AttachmentRow::from_query_result(&row, "")?;
            let values = derivatives.remove(&row.id).unwrap_or_default();
            attachment_from_row(row, values)
        })
        .collect()
}

fn attachment_from_row(
    row: AttachmentRow,
    derivatives: Vec<RequestAttachmentDerivative>,
) -> Result<RequestAttachment, PostgresError> {
    let original = match (
        row.original_manifest_id,
        row.original_size_bytes,
        row.original_sha256,
    ) {
        (Some(id), Some(size_bytes), Some(sha256)) => Some(RequestAttachmentStoredObject {
            object_key: id,
            size_bytes: size_bytes.to_u64("original manifest size")?,
            sha256,
        }),
        (None, None, None) => None,
        _ => {
            return Err(PostgresError::internal_message(
                "request media original manifest is missing",
            ));
        }
    };
    let target = serde_json::from_value::<RequestAttachmentTarget>(row.target_json)
        .map_err(PostgresError::internal)?;
    let failure = row
        .failure_json
        .map(serde_json::from_value::<RequestAttachmentFailure>)
        .transpose()
        .map_err(PostgresError::internal)?;
    Ok(RequestAttachment {
        id: row.id,
        repository_id: row.repository_id,
        request_id: row.request_id,
        uploader_user_id: row.uploader_user_id,
        upload_id: row.upload_id,
        operation_id: row.operation_id,
        target,
        filename: row.filename,
        declared_media_type: row.declared_media_type,
        detected_media_type: row.detected_media_type,
        kind: decode_enum::<RequestAttachmentKind>(row.kind)?,
        size_bytes: row.size_bytes.to_u64("attachment size")?,
        sha256: row.sha256,
        state: decode_enum::<RequestAttachmentState>(row.state)?,
        original,
        original_validated_at_unix: row
            .original_validated_at_unix
            .to_u64("original validation time")?,
        failure,
        image: match (row.image_width, row.image_height) {
            (Some(width), Some(height)) => Some(RequestAttachmentImageMetadata {
                width: width.to_u32("image width")?,
                height: height.to_u32("image height")?,
            }),
            (None, None) => None,
            _ => {
                return Err(PostgresError::internal_message(
                    "request media image metadata is incomplete",
                ));
            }
        },
        video: match (row.video_width, row.video_height, row.video_duration_millis) {
            (Some(width), Some(height), Some(duration_millis)) => {
                Some(RequestAttachmentVideoMetadata {
                    width: width.to_u32("video width")?,
                    height: height.to_u32("video height")?,
                    duration_millis: duration_millis.to_u64("video duration")?,
                })
            }
            (None, None, None) => None,
            _ => {
                return Err(PostgresError::internal_message(
                    "request media video metadata is incomplete",
                ));
            }
        },
        derivatives,
        created_at_unix: row.created_at_unix.to_u64("attachment creation time")?,
        updated_at_unix: row.updated_at_unix.to_u64("attachment update time")?,
        upload_expires_at_unix: row.upload_expires_at_unix.to_u64("upload expiry")?,
    })
}

async fn derivatives_for_attachment<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Vec<RequestAttachmentDerivative>, PostgresError> {
    conn.pg_model_all::<DerivativeRow>(
        "SELECT * FROM scope_request_media_derivatives WHERE attachment_id = $1 ORDER BY id",
        [attachment_id.into()],
    )
    .await?
    .into_iter()
    .map(derivative_from_row)
    .collect()
}

fn derivative_from_row(row: DerivativeRow) -> Result<RequestAttachmentDerivative, PostgresError> {
    let width = row.width.to_u32("derivative width")?;
    let height = row.height.to_u32("derivative height")?;
    let duration_millis = row.duration_millis.to_u64("derivative duration")?;
    Ok(RequestAttachmentDerivative {
        id: row.id,
        kind: decode_enum::<RequestAttachmentDerivativeKind>(row.kind)?,
        media_type: row.media_type,
        object: RequestAttachmentStoredObject {
            object_key: row.manifest_id,
            size_bytes: row.size_bytes.to_u64("derivative size")?,
            sha256: row.sha256,
        },
        width,
        height,
        duration_millis,
    })
}

pub(super) async fn manifest_by_id<C: ConnectionTrait>(
    conn: &C,
    manifest_id: &str,
) -> Result<Option<RequestMediaObject>, PostgresError> {
    let rows = conn
        .pg_model_all::<ManifestChunkRow>(
            "SELECT manifest.media_type, manifest.size_bytes, manifest.sha256,
                 chunk.chunk_index, chunk.object_key, chunk.plaintext_offset,
                 chunk.plaintext_size_bytes, chunk.sha256 AS chunk_sha256
             FROM scope_request_media_manifests manifest
             LEFT JOIN scope_request_media_manifest_chunks chunk ON chunk.manifest_id = manifest.id
             WHERE manifest.id = $1
             ORDER BY chunk.chunk_index",
            [manifest_id.into()],
        )
        .await?;
    let Some(manifest) = rows.first() else {
        return Ok(None);
    };
    let mut object = RequestMediaObject {
        media_type: manifest.media_type.clone(),
        plaintext_bytes: manifest.size_bytes.to_u64("manifest size")?,
        sha256: manifest.sha256.clone(),
        chunks: Vec::with_capacity(rows.len()),
    };
    for row in rows {
        match (
            row.chunk_index,
            row.object_key,
            row.plaintext_offset,
            row.plaintext_size_bytes,
            row.chunk_sha256,
        ) {
            (Some(index), Some(object_key), Some(offset), Some(size_bytes), Some(sha256)) => {
                object.chunks.push(RequestMediaChunk {
                    part_number: index.to_u32("manifest chunk index")?,
                    plaintext_offset: offset.to_u64("manifest chunk offset")?,
                    plaintext_bytes: size_bytes.to_u64("manifest chunk size")?,
                    sha256,
                    object_key,
                });
            }
            (None, None, None, None, None) => {}
            _ => {
                return Err(PostgresError::internal_message(
                    "request media manifest chunk is incomplete",
                ));
            }
        }
    }
    Ok(Some(object))
}

pub(super) async fn insert_manifest<C: ConnectionTrait>(
    conn: &C,
    manifest_id: &str,
    attachment_id: &str,
    derivative_id: Option<&str>,
    object: &RequestMediaObject,
    now_unix: u64,
) -> Result<(), PostgresError> {
    conn.pg_exec(
        "INSERT INTO scope_request_media_manifests (
            id, attachment_id, derivative_id, media_type, size_bytes, sha256, completed_at_unix
         ) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        [
            manifest_id.into(),
            attachment_id.into(),
            derivative_id.map(str::to_owned).into(),
            object.media_type.clone().into(),
            object.plaintext_bytes.to_i64("manifest size")?.into(),
            object.sha256.clone().into(),
            now_unix.to_i64("manifest completion time")?.into(),
        ],
    )
    .await?;
    for chunk in &object.chunks {
        conn.pg_exec(
            "INSERT INTO scope_request_media_manifest_chunks (
                manifest_id, chunk_index, object_key, plaintext_offset,
                plaintext_size_bytes, sha256
             ) VALUES ($1, $2, $3, $4, $5, $6)",
            [
                manifest_id.into(),
                chunk.part_number.to_i32("chunk index")?.into(),
                chunk.object_key.clone().into(),
                chunk.plaintext_offset.to_i64("chunk offset")?.into(),
                chunk.plaintext_bytes.to_i64("chunk size")?.into(),
                chunk.sha256.clone().into(),
            ],
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn bindings_for_attachment<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Vec<RequestAttachmentBinding>, PostgresError> {
    conn.pg_model_all::<BindingRow>(
        "SELECT * FROM scope_request_media_bindings WHERE attachment_id = $1 ORDER BY target_key",
        [attachment_id.into()],
    )
    .await?
    .into_iter()
    .map(binding_from)
    .collect()
}

pub(super) async fn bindings_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<BTreeMap<String, Vec<RequestAttachmentBinding>>, PostgresError> {
    let mut bindings: BTreeMap<String, Vec<RequestAttachmentBinding>> = BTreeMap::new();
    for row in conn.pg_model_all::<BindingRow>(
        "SELECT binding.* FROM scope_request_media_bindings binding
         WHERE binding.request_id = $1 AND NOT EXISTS (
             SELECT 1 FROM scope_request_media_cleanup_jobs cleanup WHERE cleanup.attachment_id = binding.attachment_id
         ) ORDER BY binding.target_key",
        [request_id.into()],
    ).await? {
        let binding = binding_from(row)?;
        bindings.entry(binding.attachment_id.clone()).or_default().push(binding);
    }
    Ok(bindings)
}

fn binding_from(row: BindingRow) -> Result<RequestAttachmentBinding, PostgresError> {
    let target = match (row.target_kind.as_str(), row.discussion_id, row.reply_id) {
        ("Description", None, None) => RequestAttachmentBindingTarget::Description,
        ("Discussion", Some(discussion_id), None) => {
            RequestAttachmentBindingTarget::Discussion { discussion_id }
        }
        ("Reply", Some(discussion_id), Some(reply_id)) => RequestAttachmentBindingTarget::Reply {
            discussion_id,
            reply_id,
        },
        _ => {
            return Err(PostgresError::internal_message(
                "request media binding target is invalid",
            ));
        }
    };
    Ok(RequestAttachmentBinding {
        attachment_id: row.attachment_id,
        request_id: row.request_id,
        target,
    })
}

pub(super) fn binding_target_parts(
    target: &RequestAttachmentBindingTarget,
) -> (String, &'static str, Option<String>, Option<String>) {
    match target {
        RequestAttachmentBindingTarget::Description => {
            ("description".to_string(), "Description", None, None)
        }
        RequestAttachmentBindingTarget::Discussion { discussion_id } => (
            format!("discussion:{discussion_id}"),
            "Discussion",
            Some(discussion_id.clone()),
            None,
        ),
        RequestAttachmentBindingTarget::Reply {
            discussion_id,
            reply_id,
        } => (
            format!("reply:{reply_id}"),
            "Reply",
            Some(discussion_id.clone()),
            Some(reply_id.clone()),
        ),
    }
}

pub(super) async fn lock_attachment_row<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<Option<QueryResult>, PostgresError> {
    conn.pg_one(
        "SELECT * FROM scope_request_media_attachments WHERE id = $1 FOR UPDATE",
        [attachment_id.into()],
    )
    .await
}

pub(super) async fn lock_attachment<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<RequestAttachment, PostgresError> {
    lock_attachment_row(conn, attachment_id)
        .await?
        .ok_or_else(|| PostgresError::not_found("request attachment not found"))?;
    attachment_by_id(conn, attachment_id)
        .await?
        .ok_or_else(|| PostgresError::not_found("request attachment not found"))
}

pub(super) async fn lock_processing_job<C: ConnectionTrait>(
    conn: &C,
    attachment_id: &str,
) -> Result<bool, PostgresError> {
    Ok(conn
        .pg_one(
            "SELECT attachment_id FROM scope_request_media_processing_jobs
             WHERE attachment_id = $1 FOR UPDATE",
            [attachment_id.into()],
        )
        .await?
        .is_some())
}
