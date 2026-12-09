use super::entities;
use crate::error::PostgresError;
use scope_domain::content_ref::ContentRef;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

pub(in crate::db) fn encode_content_ref(content_ref: &ContentRef) -> Result<String, PostgresError> {
    serde_json::to_string(content_ref).map_err(PostgresError::internal)
}

pub(in crate::db) fn decode_content_ref(encoded: &str) -> Result<ContentRef, PostgresError> {
    serde_json::from_str(encoded).map_err(PostgresError::internal)
}

#[cfg(test)]
pub(super) async fn insert_object_reference<C>(
    conn: &C,
    ref_kind: &str,
    ref_id: &str,
    object: &scope_domain::content::SourceBlob,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    use sea_orm::{ActiveModelTrait, IntoActiveModel};
    entities::object_reference::Model {
        object_key: encode_content_ref(&object.content_ref)?,
        ref_kind: ref_kind.to_string(),
        ref_id: ref_id.to_string(),
    }
    .into_active_model()
    .insert(conn)
    .await?;
    Ok(())
}

pub(super) async fn delete_repository_object_references<C>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    entities::object_reference::Entity::delete_many()
        .filter(
            entities::object_reference::Column::RefKind.is_in(["file_change", "visibility_change"]),
        )
        .filter(entities::object_reference::Column::RefId.starts_with(format!("{repo_id}:")))
        .exec(conn)
        .await?;

    Ok(())
}
