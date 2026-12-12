use super::entities;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, sea_query::Expr,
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

pub(super) async fn request_by_id<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<Request>, PostgresError> {
    entities::request::Entity::find_by_id(request_id.to_string())
        .one(conn)
        .await?
        .map(entities::request::Model::try_into_domain)
        .transpose()
}

pub(super) async fn request_by_name<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    request_name: &str,
) -> Result<Option<Request>, PostgresError> {
    use entities::request::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RepoId.eq(repo_id.to_string()))
        .filter(Column::Name.eq(request_name.to_string()))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn request_by_github_issue_number<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    github_issue_number: u64,
) -> Result<Option<Request>, PostgresError> {
    use entities::request::{Column, Entity, Model};
    let Ok(github_issue_number) = i64::try_from(github_issue_number) else {
        return Ok(None);
    };
    Entity::find()
        .filter(Column::RepoId.eq(repo_id))
        .filter(Column::GithubIssueNumber.eq(github_issue_number))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn requests_by_repo_id<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Vec<Request>, PostgresError> {
    use entities::request::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RepoId.eq(repo_id.to_string()))
        .order_by_asc(Column::Id)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn public_draft_count<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    author_user_id: &str,
) -> Result<usize, PostgresError> {
    use entities::request::{Column, Entity};
    let count = Entity::find()
        .filter(Column::RepoId.eq(repo_id))
        .filter(Column::AuthorUserId.eq(author_user_id))
        .filter(Column::AuthorRole.eq(entities::encode_enum(RequestActorRole::Public)?))
        .filter(Column::SubmittedAtUnix.is_null())
        .filter(Column::ClosedAtUnix.is_null())
        .filter(Column::MergedAtUnix.is_null())
        .count(conn)
        .await?;
    usize::try_from(count).map_err(PostgresError::internal)
}

pub(super) async fn request_events_by_request_id<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestEvent>, PostgresError> {
    use entities::request_event::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id.to_string()))
        .order_by_asc(Column::CreatedAtUnix)
        .order_by_asc(Column::Position)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn request_events_after_position<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    after_position: u64,
    limit: u64,
) -> Result<Vec<RequestEvent>, PostgresError> {
    use entities::request_event::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(
            Column::Position.gt(i64::try_from(after_position).map_err(PostgresError::internal)?),
        )
        .order_by_asc(Column::Position)
        .limit(limit)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn latest_request_events<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    limit: u64,
) -> Result<Vec<RequestEvent>, PostgresError> {
    use entities::request_event::{Column, Entity, Model};
    let mut events = Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .order_by_desc(Column::Position)
        .limit(limit)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect::<Result<Vec<_>, _>>()?;
    events.reverse();
    Ok(events)
}

pub(super) async fn request_event_by_id<C: ConnectionTrait>(
    conn: &C,
    event_id: &str,
) -> Result<Option<RequestEvent>, PostgresError> {
    entities::request_event::Entity::find_by_id(event_id.to_string())
        .one(conn)
        .await?
        .map(entities::request_event::Model::try_into_domain)
        .transpose()
}

pub(super) async fn insert_request_row<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
    views: &Views,
) -> Result<(), PostgresError> {
    entities::request::Model::from_domain(request, views)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

pub(super) async fn delete_request_rows<C: ConnectionTrait>(
    conn: &C,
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

pub(super) async fn save_request_row<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
) -> Result<(), PostgresError> {
    use entities::request::{Column, Entity, Model};
    let row = Model::saved_columns(request)?;
    let columns: [(Column, sea_orm::Value); 28] = [
        (Column::Name, row.name.into()),
        (Column::AuthorUserId, row.author_user_id.into()),
        (Column::AuthorRole, row.author_role.into()),
        (Column::Title, row.title.into()),
        (Column::DescriptionMarkdown, row.description_markdown.into()),
        (Column::MainAncestorOid, row.main_ancestor_oid.into()),
        (Column::BaseKind, row.base_kind.into()),
        (Column::ReviewBaseOid, row.review_base_oid.into()),
        (Column::ParentRequestId, row.parent_request_id.into()),
        (Column::ParentRevisionId, row.parent_revision_id.into()),
        (Column::ParentHeadOid, row.parent_head_oid.into()),
        (Column::StackStatus, row.stack_status.into()),
        (Column::StackDepth, row.stack_depth.into()),
        (Column::BaseVersion, row.base_version.into()),
        (Column::HeadOid, row.head_oid.into()),
        (Column::PushedAtUnix, row.pushed_at_unix.into()),
        (Column::ActivityVersion, row.activity_version.into()),
        (Column::SubmittedAtUnix, row.submitted_at_unix.into()),
        (Column::ClosedAtUnix, row.closed_at_unix.into()),
        (Column::ClosedByUserId, row.closed_by_user_id.into()),
        (Column::CloseReason, row.close_reason.into()),
        (
            Column::CloseNamedRequestId,
            row.close_named_request_id.into(),
        ),
        (Column::MergedAtUnix, row.merged_at_unix.into()),
        (Column::MergedByUserId, row.merged_by_user_id.into()),
        (Column::MergedHeadOid, row.merged_head_oid.into()),
        (Column::MergedMainOid, row.merged_main_oid.into()),
        (Column::MergedOntoMainOid, row.merged_onto_main_oid.into()),
        (Column::UpdatedAtUnix, row.updated_at_unix.into()),
    ];
    let result = columns
        .into_iter()
        .fold(
            Entity::update_many().filter(Column::Id.eq(row.id)),
            |update, (column, value)| update.col_expr(column, Expr::value(value)),
        )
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

pub(super) async fn insert_request_event_row<C: ConnectionTrait>(
    conn: &C,
    event: &RequestEvent,
) -> Result<(), PostgresError> {
    entities::request_event::Model::from_domain(event)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}
