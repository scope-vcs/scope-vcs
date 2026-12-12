use super::{
    entities,
    integer_columns::{i64_to_u64, u64_to_i64},
};
use crate::db::statement;
use crate::error::PostgresError;
use scope_domain::requests::RequestRevision;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, IntoActiveModel,
    QueryFilter, QueryOrder, QuerySelect,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct RequestRevisionWindow {
    pub revisions: Vec<RequestRevision>,
    pub has_earlier_revisions: bool,
}

pub(super) async fn revision_by_id(
    conn: &impl ConnectionTrait,
    id: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    entities::request_revision::Entity::find_by_id(id.to_string())
        .one(conn)
        .await?
        .map(entities::request_revision::Model::try_into_domain)
        .transpose()
}

fn newest_first(request_id: &str) -> sea_orm::Select<entities::request_revision::Entity> {
    use entities::request_revision::{Column, Entity};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .order_by_desc(Column::Position)
        .order_by_desc(Column::Id)
}

pub(super) async fn latest_revision_for_request(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    newest_first(request_id)
        .one(conn)
        .await?
        .map(entities::request_revision::Model::try_into_domain)
        .transpose()
}

pub(super) async fn latest_revision_through(
    conn: &impl ConnectionTrait,
    request_id: &str,
    through_position: u64,
) -> Result<Option<RequestRevision>, PostgresError> {
    newest_first(request_id)
        .filter(
            entities::request_revision::Column::Position
                .lte(u64_to_i64(through_position, "request revision position")?),
        )
        .one(conn)
        .await?
        .map(entities::request_revision::Model::try_into_domain)
        .transpose()
}

pub(super) async fn latest_revision_with_head(
    conn: &impl ConnectionTrait,
    request_id: &str,
    head_oid: &str,
) -> Result<Option<RequestRevision>, PostgresError> {
    newest_first(request_id)
        .filter(entities::request_revision::Column::NewHeadOid.eq(head_oid))
        .one(conn)
        .await?
        .map(entities::request_revision::Model::try_into_domain)
        .transpose()
}

pub(super) const CURRENT_REVISIONS: &str = "SELECT DISTINCT ON (request_id) request_id, id
     FROM scope_request_revisions WHERE request_id = ANY($1::text[])
     ORDER BY request_id, position DESC, id DESC";

#[derive(sea_orm::FromQueryResult)]
struct CurrentRevisionRow {
    request_id: String,
    id: String,
}

pub(super) async fn current_revision_ids(
    conn: &impl ConnectionTrait,
    request_ids: &[String],
) -> Result<BTreeMap<String, String>, PostgresError> {
    if request_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    Ok(CurrentRevisionRow::find_by_statement(statement(
        CURRENT_REVISIONS,
        [request_ids.to_vec().into()],
    ))
    .all(conn)
    .await?
    .into_iter()
    .map(|row| (row.request_id, row.id))
    .collect())
}

pub(super) async fn revisions_for_request_ids(
    conn: &impl ConnectionTrait,
    request_ids: &[String],
) -> Result<Vec<RequestRevision>, PostgresError> {
    if request_ids.is_empty() {
        return Ok(Vec::new());
    }
    entities::request_revision::Entity::find()
        .filter(entities::request_revision::Column::RequestId.is_in(request_ids.iter().cloned()))
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_revision::Model::try_into_domain)
        .collect()
}

pub(super) async fn revision_positions_for_request(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<BTreeMap<String, u64>, PostgresError> {
    entities::request_revision::Entity::find()
        .select_only()
        .column(entities::request_revision::Column::Id)
        .column(entities::request_revision::Column::Position)
        .filter(entities::request_revision::Column::RequestId.eq(request_id))
        .into_tuple::<(String, i64)>()
        .all(conn)
        .await?
        .into_iter()
        .map(|(id, position)| Ok((id, i64_to_u64(position, "request revision position")?)))
        .collect()
}

pub(super) async fn revision_window_for_request(
    conn: &impl ConnectionTrait,
    request_id: &str,
    selected_revision_id: Option<&str>,
    limit: u64,
) -> Result<RequestRevisionWindow, PostgresError> {
    let fetch_limit = limit.saturating_add(1);
    let mut models = newest_first(request_id)
        .limit(fetch_limit)
        .all(conn)
        .await?;
    let has_earlier_revisions = models.len() > limit as usize;
    models.truncate(limit as usize);
    let mut revisions = models
        .into_iter()
        .map(entities::request_revision::Model::try_into_domain)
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

pub(super) async fn insert_revision(
    conn: &impl ConnectionTrait,
    value: &RequestRevision,
) -> Result<(), PostgresError> {
    entities::request_revision::Model::from_domain(value)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}
