use super::persistence::attachment_by_id;
use crate::db::statement;
use crate::error::PostgresError;
use scope_domain::requests::attachments::RequestAttachment;
use sea_orm::{ConnectionTrait, QueryResult};

pub(super) async fn lock_attachment_row(
    conn: &impl ConnectionTrait,
    attachment_id: &str,
) -> Result<Option<QueryResult>, PostgresError> {
    conn.query_one_raw(statement(
        "SELECT * FROM scope_request_media_attachments WHERE id = $1 FOR UPDATE",
        [attachment_id.into()],
    ))
    .await
    .map_err(PostgresError::internal)
}

pub(super) async fn lock_attachment(
    conn: &impl ConnectionTrait,
    attachment_id: &str,
) -> Result<RequestAttachment, PostgresError> {
    lock_attachment_row(conn, attachment_id)
        .await?
        .ok_or_else(|| PostgresError::not_found("request attachment not found"))?;
    attachment_by_id(conn, attachment_id)
        .await?
        .ok_or_else(|| PostgresError::not_found("request attachment not found"))
}

pub(super) async fn lock_processing_job(
    conn: &impl ConnectionTrait,
    attachment_id: &str,
) -> Result<bool, PostgresError> {
    Ok(conn
        .query_one_raw(statement(
            "SELECT attachment_id FROM scope_request_media_processing_jobs
             WHERE attachment_id = $1 FOR UPDATE",
            [attachment_id.into()],
        ))
        .await?
        .is_some())
}
