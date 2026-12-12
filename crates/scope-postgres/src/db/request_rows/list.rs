use crate::db::integer_columns::IntColExt;
use crate::{db::entities, error::PostgresError};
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
    name: Option<String>,
    ask_number: Option<i64>,
    title: String,
    author_user_id: Option<String>,
    author_role: String,
    audience: String,
    head_oid: Option<String>,
    base_kind: Option<String>,
    review_base_oid: Option<String>,
    parent_request_id: Option<String>,
    parent_revision_id: Option<String>,
    parent_head_oid: Option<String>,
    base_version: Option<i64>,
    main_ancestor_oid: Option<String>,
    stack_status: Option<String>,
    stack_depth: Option<i32>,
    pushed_at_unix: Option<i64>,
    submitted_at_unix: Option<i64>,
    closed_at_unix: Option<i64>,
    merged_at_unix: Option<i64>,
    created_at_unix: i64,
    updated_at_unix: i64,
    activity_version: i64,
    has_pushed_head: bool,
    awaits_change: bool,
    pub(in crate::db) viewer_is_invitee: bool,
}

impl RequestListModel {
    pub(in crate::db) fn try_into_read_model(
        self,
        reader: RequestListReader<'_>,
    ) -> Result<RequestListRow, PostgresError> {
        let submitted_at_unix = self.submitted_at_unix.to_u64("request submission time")?;
        let closed_at_unix = self.closed_at_unix.to_u64("request close time")?;
        let merged_at_unix = self.merged_at_unix.to_u64("request merge time")?;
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
        let change = entities::request::ChangeColumns {
            name: self.name,
            base_kind: self.base_kind,
            review_base_oid: self.review_base_oid,
            parent_request_id: self.parent_request_id,
            parent_revision_id: self.parent_revision_id,
            parent_head_oid: self.parent_head_oid,
            base_version: self.base_version,
            stack_status: self.stack_status,
            stack_depth: self.stack_depth,
            main_ancestor_oid: self.main_ancestor_oid,
            head_oid: self.head_oid,
            pushed_at_unix: self.pushed_at_unix,
        }
        .try_into_domain()?
        .map(|change| {
            if viewer_reads_change {
                change
            } else {
                change.with_placement_hidden()
            }
        });
        let ask_number = self.ask_number.to_u64("request ask number")?;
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
            created_at_unix: self.created_at_unix.to_u64("request creation time")?,
            updated_at_unix: self.updated_at_unix.to_u64("request update time")?,
            activity_version: self.activity_version.to_u64("request activity version")?,
            has_pushed_head: self.has_pushed_head,
            awaits_change: self.awaits_change,
            viewer_reads_change,
        })
    }
}

pub(in crate::db) async fn request_list_page<C: ConnectionTrait>(
    conn: &C,
    input: RequestListPageQuery<'_>,
) -> Result<Vec<RequestListRow>, PostgresError> {
    request_list_rows(
        conn,
        request_list_select(&input)?,
        RequestListReader {
            access: &input.access,
            user_id: input.viewer_user_id,
            views: input.views,
        },
    )
    .await
}

pub(in crate::db) async fn request_list_rows<C: ConnectionTrait>(
    conn: &C,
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
) -> Result<sea_orm::Select<entities::request::Entity>, PostgresError> {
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
    ))?);
    Ok(query.order_by_asc(Column::Id))
}

pub(in crate::db) fn request_list_condition(
    predicate: &RequestListPredicate<'_>,
) -> Result<Condition, PostgresError> {
    use entities::request::Column;
    match predicate {
        RequestListPredicate::All(predicates) => predicates
            .iter()
            .try_fold(Condition::all(), |condition, predicate| {
                Ok(condition.add(request_list_condition(predicate)?))
            }),
        RequestListPredicate::Any(predicates) => predicates
            .iter()
            .try_fold(Condition::any(), |condition, predicate| {
                Ok(condition.add(request_list_condition(predicate)?))
            }),
        RequestListPredicate::View(view) => {
            Ok(Condition::all().add(Column::Audience.eq(view.as_str().to_string())))
        }
        RequestListPredicate::Submitted => {
            Ok(Condition::all().add(Column::SubmittedAtUnix.is_not_null()))
        }
        RequestListPredicate::Unsubmitted => Ok(Condition::all()
            .add(Column::SubmittedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::MergedAtUnix.is_null())),
        RequestListPredicate::Asked => Ok(Condition::all().add(Column::AskNumber.is_not_null())),
        RequestListPredicate::Closed => {
            Ok(Condition::all().add(Column::ClosedAtUnix.is_not_null()))
        }
        RequestListPredicate::Author(viewer_user_id) => {
            Ok(Condition::all().add(Column::AuthorUserId.eq(*viewer_user_id)))
        }
        RequestListPredicate::Invitee(viewer_user_id) => {
            Ok(Condition::all().add(Expr::exists(invitation_of(viewer_user_id))))
        }
    }
}

fn invitation_of(viewer_user_id: &str) -> sea_orm::sea_query::SelectStatement {
    use entities::request_invitee::{Column, Entity};
    Query::select()
        .expr(Expr::val(1))
        .from(Entity)
        .and_where(
            Expr::col((Entity, Column::RequestId))
                .equals((entities::request::Entity, entities::request::Column::Id)),
        )
        .and_where(Column::UserId.eq(viewer_user_id))
        .to_owned()
}

pub(in crate::db) fn request_list_projection(
    viewer_user_id: Option<&str>,
) -> sea_orm::Select<entities::request::Entity> {
    use entities::request::{Column, Entity};
    Entity::find()
        .select_only()
        .column(Column::Id)
        .column(Column::Name)
        .column(Column::AskNumber)
        .column(Column::Title)
        .column(Column::AuthorUserId)
        .column(Column::AuthorRole)
        .column(Column::Audience)
        .column(Column::HeadOid)
        .column(Column::BaseKind)
        .column(Column::ReviewBaseOid)
        .column(Column::ParentRequestId)
        .column(Column::ParentRevisionId)
        .column(Column::ParentHeadOid)
        .column(Column::BaseVersion)
        .column(Column::MainAncestorOid)
        .column(Column::StackStatus)
        .column(Column::StackDepth)
        .column(Column::PushedAtUnix)
        .column(Column::SubmittedAtUnix)
        .column(Column::ClosedAtUnix)
        .column(Column::MergedAtUnix)
        .column(Column::CreatedAtUnix)
        .column(Column::UpdatedAtUnix)
        .column(Column::ActivityVersion)
        .expr_as(
            Expr::col(Column::PushedAtUnix).is_not_null(),
            "has_pushed_head",
        )
        .expr_as(
            Expr::col(Column::AskNumber)
                .is_not_null()
                .and(Expr::col(Column::PushedAtUnix).is_null()),
            "awaits_change",
        )
        .expr_as(
            match viewer_user_id {
                Some(viewer_user_id) => Expr::exists(invitation_of(viewer_user_id)),
                None => Expr::val(false),
            },
            "viewer_is_invitee",
        )
}
