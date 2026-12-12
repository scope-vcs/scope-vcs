use super::entities;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use {
    crate::error::PostgresError,
    scope_domain::requests::{Request, RequestActorRole, RequestEvent},
    scope_domain::views::Views,
};

mod list;
pub use list::{RequestListCursor, RequestListPageQuery, RequestListRow};
pub(super) use list::{
    RequestListModel, RequestListReader, request_list_condition, request_list_page,
    request_list_projection, request_list_rows,
};

pub(super) async fn request_by_id(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<Option<Request>, PostgresError> {
    entities::request::Entity::find_by_id(request_id.to_string())
        .one(conn)
        .await?
        .map(entities::request::Model::try_into_domain)
        .transpose()
}

pub(super) async fn request_by_name(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    request_name: &str,
) -> Result<Option<Request>, PostgresError> {
    entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id.to_string()))
        .filter(entities::request::Column::Name.eq(request_name.to_string()))
        .one(conn)
        .await?
        .map(entities::request::Model::try_into_domain)
        .transpose()
}

pub(super) async fn request_by_github_issue_number(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    github_issue_number: u64,
) -> Result<Option<Request>, PostgresError> {
    let Ok(github_issue_number) = i64::try_from(github_issue_number) else {
        return Ok(None);
    };
    entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id))
        .filter(entities::request::Column::GithubIssueNumber.eq(github_issue_number))
        .one(conn)
        .await?
        .map(entities::request::Model::try_into_domain)
        .transpose()
}

pub(super) async fn requests_by_repo_id(
    conn: &impl ConnectionTrait,
    repo_id: &str,
) -> Result<Vec<Request>, PostgresError> {
    entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id.to_string()))
        .order_by_asc(entities::request::Column::Id)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request::Model::try_into_domain)
        .collect()
}

pub(super) async fn public_draft_count<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    author_user_id: &str,
) -> Result<usize, PostgresError> {
    let count = entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id))
        .filter(entities::request::Column::AuthorUserId.eq(author_user_id))
        .filter(
            entities::request::Column::AuthorRole
                .eq(entities::encode_enum(RequestActorRole::Public)?),
        )
        .filter(entities::request::Column::SubmittedAtUnix.is_null())
        .filter(entities::request::Column::ClosedAtUnix.is_null())
        .filter(entities::request::Column::MergedAtUnix.is_null())
        .count(conn)
        .await?;
    usize::try_from(count).map_err(PostgresError::internal)
}

pub(super) async fn request_events_by_request_id(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<Vec<RequestEvent>, PostgresError> {
    entities::request_event::Entity::find()
        .filter(entities::request_event::Column::RequestId.eq(request_id.to_string()))
        .order_by_asc(entities::request_event::Column::CreatedAtUnix)
        .order_by_asc(entities::request_event::Column::Position)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_event::Model::try_into_domain)
        .collect()
}

pub(super) async fn request_events_after_position(
    conn: &impl ConnectionTrait,
    request_id: &str,
    after_position: u64,
    limit: u64,
) -> Result<Vec<RequestEvent>, PostgresError> {
    entities::request_event::Entity::find()
        .filter(entities::request_event::Column::RequestId.eq(request_id))
        .filter(
            entities::request_event::Column::Position
                .gt(i64::try_from(after_position).map_err(PostgresError::internal)?),
        )
        .order_by_asc(entities::request_event::Column::Position)
        .limit(limit)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_event::Model::try_into_domain)
        .collect()
}

pub(super) async fn latest_request_events(
    conn: &impl ConnectionTrait,
    request_id: &str,
    limit: u64,
) -> Result<Vec<RequestEvent>, PostgresError> {
    let mut events = entities::request_event::Entity::find()
        .filter(entities::request_event::Column::RequestId.eq(request_id))
        .order_by_desc(entities::request_event::Column::Position)
        .limit(limit)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_event::Model::try_into_domain)
        .collect::<Result<Vec<_>, _>>()?;
    events.reverse();
    Ok(events)
}

pub(super) async fn request_event_by_id(
    conn: &impl ConnectionTrait,
    event_id: &str,
) -> Result<Option<RequestEvent>, PostgresError> {
    entities::request_event::Entity::find_by_id(event_id.to_string())
        .one(conn)
        .await?
        .map(entities::request_event::Model::try_into_domain)
        .transpose()
}

pub(super) async fn insert_request_row(
    conn: &impl ConnectionTrait,
    request: &Request,
    views: &Views,
) -> Result<(), PostgresError> {
    entities::request::Model::from_domain(request, views)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

pub(super) async fn delete_request_rows(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<(), PostgresError> {
    entities::request_invitee::Entity::delete_many()
        .filter(entities::request_invitee::Column::RequestId.eq(request_id.to_string()))
        .exec(conn)
        .await?;
    entities::request_event::Entity::delete_many()
        .filter(entities::request_event::Column::RequestId.eq(request_id.to_string()))
        .exec(conn)
        .await?;
    entities::request::Entity::delete_by_id(request_id.to_string())
        .exec(conn)
        .await?;
    Ok(())
}

pub(super) async fn save_request_row(
    conn: &impl ConnectionTrait,
    request: &Request,
) -> Result<(), PostgresError> {
    use entities::request::{Column, Entity, Model};

    let mut row = Model::saved_columns(request)?.into_active_model();
    for column in [
        Column::Name,
        Column::AuthorUserId,
        Column::AuthorRole,
        Column::Title,
        Column::DescriptionMarkdown,
        Column::MainAncestorOid,
        Column::BaseKind,
        Column::ReviewBaseOid,
        Column::ParentRequestId,
        Column::ParentRevisionId,
        Column::ParentHeadOid,
        Column::StackStatus,
        Column::StackDepth,
        Column::BaseVersion,
        Column::HeadOid,
        Column::PushedAtUnix,
        Column::ActivityVersion,
        Column::SubmittedAtUnix,
        Column::ClosedAtUnix,
        Column::ClosedByUserId,
        Column::CloseReason,
        Column::CloseNamedRequestId,
        Column::MergedAtUnix,
        Column::MergedByUserId,
        Column::MergedHeadOid,
        Column::MergedMainOid,
        Column::MergedOntoMainOid,
        Column::UpdatedAtUnix,
    ] {
        row.reset(column);
    }
    let result = Entity::update_many()
        .filter(Column::Id.eq(&request.id))
        .set(row)
        .exec(conn)
        .await
        .map_err(super::request_links::named_request_gone)?;
    if result.rows_affected == 0 {
        return Err(PostgresError::internal_message(
            "request row missing during update",
        ));
    }
    Ok(())
}

pub(super) async fn insert_request_event_row(
    conn: &impl ConnectionTrait,
    event: &RequestEvent,
) -> Result<(), PostgresError> {
    entities::request_event::Model::from_domain(event)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}
