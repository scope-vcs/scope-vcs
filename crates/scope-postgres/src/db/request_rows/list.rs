use crate::{
    db::{
        entities,
        integer_columns::{i64_to_u64, optional_i64_to_u64},
    },
    error::PostgresError,
};
use scope_domain::{
    repository::access::RepositoryAccess,
    requests::{
        REQUEST_LIST_MAX_PAGE_SIZE, RequestActorRole, RequestChange, RequestChangeSubject,
        RequestListPredicate, RequestState, RequestViewer, request_ask_handle,
        request_change_visible, request_list_predicate,
    },
    views::{ViewId, Views},
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, ExprTrait, FromQueryResult, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Expr, Query},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestListRow {
    pub id: String,
    pub handle: String,
    pub ask_number: Option<u64>,
    pub title: String,
    pub author_user_id: Option<String>,
    pub author_role: RequestActorRole,
    pub view: ViewId,
    pub change: Option<RequestChange>,
    pub state: RequestState,
    pub submitted_at_unix: Option<u64>,
    pub closed_at_unix: Option<u64>,
    pub merged_at_unix: Option<u64>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
    pub activity_version: u64,
    pub has_pushed_head: bool,
    pub awaits_change: bool,
    pub viewer_reads_change: bool,
}

#[derive(Clone, Copy)]
pub(in crate::db) struct RequestListReader<'a> {
    pub(in crate::db) access: &'a RepositoryAccess,
    pub(in crate::db) user_id: Option<&'a str>,
    pub(in crate::db) views: &'a Views,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestListCursor<'a> {
    LegacyId(&'a str),
    Created { created_at_unix: i64, id: &'a str },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestListPageQuery<'a> {
    pub repo_id: &'a str,
    pub viewer_user_id: Option<&'a str>,
    pub access: RepositoryAccess,
    pub views: &'a Views,
    pub after: Option<RequestListCursor<'a>>,
    pub name: Option<&'a str>,
    pub limit: u64,
}

#[derive(Clone, Debug, FromQueryResult)]
pub(in crate::db) struct RequestListModel {
    pub(in crate::db) id: String,
    ask_number: Option<i64>,
    title: String,
    author_user_id: Option<String>,
    author_role: String,
    audience: String,
    #[sea_orm(nested)]
    change: entities::request::ChangeColumns,
    submitted_at_unix: Option<i64>,
    closed_at_unix: Option<i64>,
    merged_at_unix: Option<i64>,
    created_at_unix: i64,
    updated_at_unix: i64,
    activity_version: i64,
    pub(in crate::db) viewer_is_invitee: bool,
}

impl RequestListModel {
    pub(in crate::db) fn try_into_read_model(
        self,
        reader: RequestListReader<'_>,
    ) -> Result<RequestListRow, PostgresError> {
        let submitted_at_unix =
            optional_i64_to_u64(self.submitted_at_unix, "request submission time")?;
        let closed_at_unix = optional_i64_to_u64(self.closed_at_unix, "request close time")?;
        let merged_at_unix = optional_i64_to_u64(self.merged_at_unix, "request merge time")?;
        let view = ViewId::parse(&self.audience).map_err(PostgresError::internal)?;
        let viewer_reads_change = request_change_visible(
            RequestChangeSubject {
                view: &view,
                author_user_id: self.author_user_id.as_deref(),
                submitted: submitted_at_unix.is_some(),
            },
            &RequestViewer::new(
                reader.access.clone(),
                reader.user_id,
                self.viewer_is_invitee,
            ),
            reader.views,
        );
        let has_pushed_head = self.change.pushed_at_unix.is_some();
        let change = self.change.try_into_domain()?.map(|change| {
            if viewer_reads_change {
                change
            } else {
                change.with_placement_hidden()
            }
        });
        let ask_number = optional_i64_to_u64(self.ask_number, "request ask number")?;
        let handle = match (ask_number, &change) {
            (Some(number), _) => request_ask_handle(number),
            (None, Some(change)) => change.branch_name.clone(),
            (None, None) => {
                return Err(PostgresError::internal_message(
                    "a listed request needs an ask or a change",
                ));
            }
        };
        Ok(RequestListRow {
            id: self.id,
            handle,
            ask_number,
            title: self.title,
            author_user_id: self.author_user_id,
            author_role: entities::decode_enum(self.author_role)?,
            view,
            change,
            state: RequestState::from_timestamps(
                merged_at_unix,
                closed_at_unix,
                submitted_at_unix,
                ask_number.is_some(),
            ),
            submitted_at_unix,
            closed_at_unix,
            merged_at_unix,
            created_at_unix: i64_to_u64(self.created_at_unix, "request creation time")?,
            updated_at_unix: i64_to_u64(self.updated_at_unix, "request update time")?,
            activity_version: i64_to_u64(self.activity_version, "request activity version")?,
            has_pushed_head,
            awaits_change: ask_number.is_some() && !has_pushed_head,
            viewer_reads_change,
        })
    }
}

pub(in crate::db) async fn request_list_page(
    conn: &impl ConnectionTrait,
    input: RequestListPageQuery<'_>,
) -> Result<Vec<RequestListRow>, PostgresError> {
    request_list_rows(
        conn,
        request_list_select(&input),
        RequestListReader {
            access: &input.access,
            user_id: input.viewer_user_id,
            views: input.views,
        },
    )
    .await
}

pub(in crate::db) async fn request_list_rows(
    conn: &impl ConnectionTrait,
    query: sea_orm::Select<entities::request::Entity>,
    reader: RequestListReader<'_>,
) -> Result<Vec<RequestListRow>, PostgresError> {
    query
        .into_model::<RequestListModel>()
        .all(conn)
        .await?
        .into_iter()
        .map(|row| row.try_into_read_model(reader))
        .collect()
}

fn request_list_select(
    input: &RequestListPageQuery<'_>,
) -> sea_orm::Select<entities::request::Entity> {
    use entities::request::Column;

    let mut query = request_list_projection(input.viewer_user_id)
        .filter(Column::RepoId.eq(input.repo_id))
        .limit(std::cmp::min(
            input.limit,
            (REQUEST_LIST_MAX_PAGE_SIZE + 1) as u64,
        ));
    if let Some(RequestListCursor::LegacyId(id)) = input.after {
        query = query.filter(Column::Id.gt(id));
    } else {
        query = query.order_by_desc(Column::CreatedAtUnix);
        if let Some(RequestListCursor::Created {
            created_at_unix,
            id,
        }) = input.after
        {
            query = query.filter(
                Column::CreatedAtUnix
                    .lt(created_at_unix)
                    .or(Column::CreatedAtUnix
                        .eq(created_at_unix)
                        .and(Column::Id.gt(id))),
            );
        }
    }
    if let Some(name) = input.name {
        query = query.filter(Column::Name.eq(name));
    }
    query = query.filter(request_list_condition(&request_list_predicate(
        input.access.clone(),
        input.viewer_user_id,
        input.views,
    )));
    query.order_by_asc(Column::Id)
}

pub(in crate::db) fn request_list_condition(predicate: &RequestListPredicate<'_>) -> Condition {
    use RequestListPredicate::*;
    use entities::request::Column;

    match predicate {
        All(predicates) => predicates.iter().fold(Condition::all(), |condition, item| {
            condition.add(request_list_condition(item))
        }),
        Any(predicates) => predicates.iter().fold(Condition::any(), |condition, item| {
            condition.add(request_list_condition(item))
        }),
        View(view) => Condition::all().add(Column::Audience.eq(view.as_str())),
        Submitted => Condition::all().add(Column::SubmittedAtUnix.is_not_null()),
        Unsubmitted => Condition::all()
            .add(Column::SubmittedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::MergedAtUnix.is_null()),
        Asked => Condition::all().add(Column::AskNumber.is_not_null()),
        Closed => Condition::all().add(Column::ClosedAtUnix.is_not_null()),
        Author(user_id) => Condition::all().add(Column::AuthorUserId.eq(*user_id)),
        Invitee(user_id) => Condition::all().add(Expr::exists(invitation_of(user_id))),
    }
}

fn invitation_of(viewer_user_id: &str) -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .expr(Expr::val(1))
        .from(entities::request_invitee::Entity)
        .and_where(
            Expr::col((
                entities::request_invitee::Entity,
                entities::request_invitee::Column::RequestId,
            ))
            .equals((entities::request::Entity, entities::request::Column::Id)),
        )
        .and_where(entities::request_invitee::Column::UserId.eq(viewer_user_id))
        .to_owned()
}

pub(in crate::db) fn request_list_projection(
    viewer_user_id: Option<&str>,
) -> sea_orm::Select<entities::request::Entity> {
    use entities::request::Column;
    entities::request::Entity::find()
        .select_only()
        .columns([
            Column::Id,
            Column::Name,
            Column::AskNumber,
            Column::Title,
            Column::AuthorUserId,
            Column::AuthorRole,
            Column::Audience,
            Column::HeadOid,
            Column::BaseKind,
            Column::ReviewBaseOid,
            Column::ParentRequestId,
            Column::ParentRevisionId,
            Column::ParentHeadOid,
            Column::BaseVersion,
            Column::MainAncestorOid,
            Column::StackStatus,
            Column::StackDepth,
            Column::PushedAtUnix,
            Column::SubmittedAtUnix,
            Column::ClosedAtUnix,
            Column::MergedAtUnix,
            Column::CreatedAtUnix,
            Column::UpdatedAtUnix,
            Column::ActivityVersion,
        ])
        .expr_as(
            match viewer_user_id {
                Some(viewer_user_id) => Expr::exists(invitation_of(viewer_user_id)),
                None => Expr::val(false),
            },
            "viewer_is_invitee",
        )
}
