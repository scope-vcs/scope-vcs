use super::persistence::attachment_by_id;
use crate::db::sql::PgConnExt;
use crate::error::PostgresError;
use scope_domain::requests::attachments::RequestAttachment;
use sea_orm::{ConnectionTrait, QueryResult};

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
