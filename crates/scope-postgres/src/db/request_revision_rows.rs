use super::entities;
use crate::db::sql::RowExt;
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::requests::RequestRevision;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, QuerySelect,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct RequestRevisionWindow {
    pub revisions: Vec<RequestRevision>,
    pub has_earlier_revisions: bool,
}

pub(super) async fn revision_by_id<C: ConnectionTrait>(
    conn: &C,
    id: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    entities::request_revision::Entity::find_by_id(id.to_string())
        .one(conn)
        .await?
        .map(entities::request_revision::Model::try_into_domain)
        .transpose()
}

pub(super) async fn revisions_by_ids<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    ids: impl IntoIterator<Item = String>,
) -> Result<Vec<RequestRevision>, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::Id.is_in(ids))
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn latest_revision_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .order_by_desc(Column::Position)
        .order_by_desc(Column::Id)
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn latest_revision_through<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    through_position: u64,
) -> Result<Option<RequestRevision>, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::Position.lte(through_position.to_i64("request revision position")?))
        .order_by_desc(Column::Position)
        .order_by_desc(Column::Id)
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn latest_revision_with_head<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    head_oid: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::NewHeadOid.eq(head_oid))
        .order_by_desc(Column::Position)
        .order_by_desc(Column::Id)
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn current_revision_ids<C: ConnectionTrait>(
    conn: &C,
    request_ids: &[String],
) -> Result<BTreeMap<String, String>, PostgresError> {
    if request_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let placeholders = (1..=request_ids.len())
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(",");
    conn.pg_all(
        format!(
            "SELECT DISTINCT ON (request_id) request_id, id FROM scope_request_revisions WHERE request_id IN ({placeholders}) ORDER BY request_id, position DESC, id DESC"
        ),
        request_ids.iter().map(|id| id.clone().into()),
    )
    .await?
    .iter()
    .map(|row| Ok((row.col("request_id")?, row.col("id")?)))
    .collect()
}

pub(super) async fn revisions_for_request_ids<C: ConnectionTrait>(
    conn: &C,
    request_ids: &[String],
) -> Result<Vec<RequestRevision>, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    if request_ids.is_empty() {
        return Ok(Vec::new());
    }
    Entity::find()
        .filter(Column::RequestId.is_in(request_ids.iter().cloned()))
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn revision_positions_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<BTreeMap<String, u64>, PostgresError> {
    use entities::request_revision::{Column, Entity};
    Entity::find()
        .select_only()
        .column(Column::Id)
        .column(Column::Position)
        .filter(Column::RequestId.eq(request_id))
        .into_tuple::<(String, i64)>()
        .all(conn)
        .await?
        .into_iter()
        .map(|(id, position)| Ok((id, position.to_u64("request revision position")?)))
        .collect()
}

pub(super) async fn revision_window_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    selected_revision_id: Option<&str>,
    limit: u64,
) -> Result<RequestRevisionWindow, PostgresError> {
    use entities::request_revision::{Column, Entity, Model};
    let fetch_limit = limit.saturating_add(1);
    let mut models = Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .order_by_desc(Column::Position)
        .order_by_desc(Column::Id)
        .limit(fetch_limit)
        .all(conn)
        .await?;
    let has_earlier_revisions = models.len() > limit as usize;
    models.truncate(limit as usize);
    let mut revisions = models
        .into_iter()
        .map(Model::try_into_domain)
        .collect::<Result<Vec<_>, _>>()?;

    if let Some(selected_revision_id) = selected_revision_id
        && !revisions
            .iter()
            .any(|revision| revision.id == selected_revision_id)
        && let Some(selected) = revision_by_id(conn, selected_revision_id)
            .await?
            .filter(|revision| revision.request_id == request_id)
    {
        revisions.push(selected);
    }
    revisions.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(RequestRevisionWindow {
        revisions,
        has_earlier_revisions,
    })
}

pub(super) async fn insert_revision<C: ConnectionTrait>(
    conn: &C,
    value: &RequestRevision,
) -> Result<(), PostgresError> {
    entities::request_revision::Model::from_domain(value)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}
