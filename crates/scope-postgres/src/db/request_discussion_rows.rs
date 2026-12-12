use super::entities;
use crate::db::sql::{PgConnExt, RowExt};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult,
    IntoActiveModel, QueryFilter, QueryOrder, QueryResult, QuerySelect, sea_query::Expr,
};
use std::collections::BTreeMap;
use {
    crate::error::PostgresError,
    scope_domain::requests::{
        RequestDiscussion, RequestDiscussionAuthor, RequestDiscussionReadState,
        RequestDiscussionReply,
    },
};

#[derive(Clone, Debug)]
pub struct RequestDiscussionReplyReadModel {
    pub reply: RequestDiscussionReply,
    pub reply_to: Option<RequestDiscussionReplyReferenceReadModel>,
}

#[derive(Clone, Debug)]
pub struct RequestDiscussionReplyReferenceReadModel {
    pub id: String,
    pub position: u64,
    pub author: RequestDiscussionAuthor,
    pub body_markdown: String,
}

pub(super) struct DiscussionPageFilter<'a> {
    pub discussion_id: Option<&'a str>,
    pub revision_id: Option<&'a str>,
    pub commit_oid: Option<&'a str>,
    pub include_revision_anchor: bool,
    pub include_carried_line_anchors: bool,
}

pub(super) async fn discussion_by_id<C: ConnectionTrait>(
    conn: &C,
    id: &str,
) -> Result<Option<RequestDiscussion>, PostgresError> {
    entities::request_discussion::Entity::find_by_id(id.to_string())
        .one(conn)
        .await?
        .map(entities::request_discussion::Model::try_into_domain)
        .transpose()
}

pub(super) async fn discussion_by_client_id<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    author_user_id: &str,
    client_discussion_id: &str,
) -> Result<Option<RequestDiscussion>, PostgresError> {
    use entities::request_discussion::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::AuthorUserId.eq(author_user_id))
        .filter(Column::ClientDiscussionId.eq(client_discussion_id))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn github_discussion_by_client_id<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    client_discussion_id: &str,
) -> Result<Option<RequestDiscussion>, PostgresError> {
    use entities::request_discussion::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::AuthorGithubUserId.is_not_null())
        .filter(Column::ClientDiscussionId.eq(client_discussion_id))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn discussions_page_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    snapshot_version: u64,
    cursor: Option<(u64, String)>,
    filter: DiscussionPageFilter<'_>,
    limit: u64,
) -> Result<Vec<RequestDiscussion>, PostgresError> {
    use entities::request_discussion::{Column, Entity, Model};
    let snapshot = i64::try_from(snapshot_version).map_err(PostgresError::internal)?;
    let cursor = cursor
        .map(|(position, id)| {
            Ok::<_, PostgresError>((
                i64::try_from(position).map_err(PostgresError::internal)?,
                id,
            ))
        })
        .transpose()?;
    let mut query = Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::OpenedPosition.lte(snapshot))
        .order_by_desc(Column::OpenedPosition)
        .order_by_asc(Column::Id)
        .limit(limit);
    if let Some(discussion_id) = filter.discussion_id {
        query = query.filter(Column::Id.eq(discussion_id));
    }
    if let Some(revision_id) = filter.revision_id {
        let mut revision_filter = Condition::any().add(Column::RevisionId.eq(revision_id));
        if filter.include_carried_line_anchors {
            revision_filter = revision_filter.add(
                Condition::all()
                    .add(Column::RevisionId.ne(revision_id))
                    .add(Column::LineSide.is_not_null()),
            );
        }
        query = query.filter(revision_filter);
    }
    if let Some(commit_oid) = filter.commit_oid {
        let commit_filter = if filter.include_revision_anchor {
            Condition::any()
                .add(Column::CommitOid.eq(commit_oid))
                .add(Column::CommitOid.is_null())
        } else {
            Condition::all().add(Column::CommitOid.eq(commit_oid))
        };
        query = query.filter(commit_filter);
    }
    if let Some((position, id)) = cursor {
        query = query.filter(
            Condition::any()
                .add(Column::OpenedPosition.lt(position))
                .add(
                    Condition::all()
                        .add(Column::OpenedPosition.eq(position))
                        .add(Column::Id.gt(id)),
                ),
        );
    }
    query
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn changed_discussions_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    after_position: u64,
    limit: u64,
) -> Result<Vec<RequestDiscussion>, PostgresError> {
    use entities::request_discussion::{Column, Entity, Model};
    let after_position = i64::try_from(after_position).map_err(PostgresError::internal)?;
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::LastActivityPosition.gt(after_position))
        .order_by_asc(Column::LastActivityPosition)
        .order_by_asc(Column::Id)
        .limit(limit)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

pub(super) async fn replies_for_discussion<C: ConnectionTrait>(
    conn: &C,
    discussion_id: &str,
    before_position: Option<u64>,
    limit: u64,
) -> Result<Vec<RequestDiscussionReplyReadModel>, PostgresError> {
    let mut replies = conn
        .pg_all(
            r#"
            SELECT replies.id, replies.discussion_id, replies.position,
                   replies.author_user_id, replies.body_markdown,
                   replies.reply_to_reply_id, replies.client_reply_id,
                   replies.created_at_unix, replies.author_github_user_id,
                   replies.source_url,
                   target.id AS target_id,
                   target.position AS target_position,
                   target.author_user_id AS target_author_user_id,
                   target.author_github_user_id AS target_author_github_user_id,
                   target.source_url AS target_source_url,
                   target.body_markdown AS target_body_markdown
            FROM scope_request_discussion_replies replies
            LEFT JOIN scope_request_discussion_replies target
              ON target.id = replies.reply_to_reply_id
             AND target.discussion_id = replies.discussion_id
             AND target.position < replies.position
            WHERE replies.discussion_id = $1
              AND ($2::bigint IS NULL OR replies.position < $2)
            ORDER BY replies.position DESC, replies.id DESC
            LIMIT $3
            "#,
            vec![
                discussion_id.to_string().into(),
                before_position
                    .map(i64::try_from)
                    .transpose()
                    .map_err(PostgresError::internal)?
                    .into(),
                i64::try_from(limit)
                    .map_err(PostgresError::internal)?
                    .into(),
            ],
        )
        .await?
        .iter()
        .map(reply_read_model)
        .collect::<Result<Vec<_>, _>>()?;
    replies.reverse();
    Ok(replies)
}

pub(super) async fn reply_previews_for_discussions<C: ConnectionTrait>(
    conn: &C,
    discussion_ids: &[String],
) -> Result<BTreeMap<String, (u64, Vec<RequestDiscussionReplyReadModel>)>, PostgresError> {
    if discussion_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let placeholders = (1..=discussion_ids.len())
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "WITH ranked AS ( \
           SELECT replies.*, \
             COUNT(*) OVER (PARTITION BY discussion_id) AS reply_count, \
             ROW_NUMBER() OVER (PARTITION BY discussion_id ORDER BY position DESC, id DESC) AS row_number \
           FROM scope_request_discussion_replies replies \
           WHERE discussion_id IN ({placeholders}) \
         ) \
         SELECT replies.id, replies.discussion_id, replies.position, \
           replies.author_user_id, replies.body_markdown, replies.reply_to_reply_id, \
           replies.client_reply_id, replies.created_at_unix, replies.reply_count, \
           replies.author_github_user_id, replies.source_url, \
           target.id AS target_id, target.position AS target_position, \
           target.author_user_id AS target_author_user_id, \
           target.author_github_user_id AS target_author_github_user_id, \
           target.source_url AS target_source_url, \
           target.body_markdown AS target_body_markdown \
         FROM ranked replies \
         LEFT JOIN scope_request_discussion_replies target \
           ON target.id = replies.reply_to_reply_id \
          AND target.discussion_id = replies.discussion_id \
          AND target.position < replies.position \
         WHERE replies.row_number <= 3 \
         ORDER BY replies.discussion_id ASC, replies.position ASC, replies.id ASC"
    );
    let rows = conn
        .pg_all(sql, discussion_ids.iter().cloned().map(Into::into))
        .await?;
    let mut result = BTreeMap::<String, (u64, Vec<RequestDiscussionReplyReadModel>)>::new();
    for row in rows {
        let discussion_id = row.col::<String>("discussion_id")?;
        let count = row
            .col::<i64>("reply_count")?
            .try_into()
            .map_err(PostgresError::internal)?;
        let entry = result
            .entry(discussion_id)
            .or_insert_with(|| (count, Vec::new()));
        entry.1.push(reply_read_model(&row)?);
    }
    Ok(result)
}

fn reply_read_model(row: &QueryResult) -> Result<RequestDiscussionReplyReadModel, PostgresError> {
    let reply =
        entities::request_discussion_reply::Model::from_query_result(row, "")?.try_into_domain()?;
    let reply_to = row
        .col::<Option<String>>("target_id")?
        .map(|id| {
            Ok::<_, PostgresError>(RequestDiscussionReplyReferenceReadModel {
                id,
                position: row
                    .col::<i64>("target_position")?
                    .try_into()
                    .map_err(PostgresError::internal)?,
                author: entities::discussion_author(entities::AuthorColumns {
                    user_id: row.col("target_author_user_id")?,
                    github_user_id: row.col("target_author_github_user_id")?,
                    source_url: row.col("target_source_url")?,
                })?,
                body_markdown: row.col("target_body_markdown")?,
            })
        })
        .transpose()?;
    if reply.reply_to_reply_id.is_some() && reply_to.is_none() {
        return Err(PostgresError::internal_message(format!(
            "discussion reply {} has an invalid reply target",
            reply.id
        )));
    }
    Ok(RequestDiscussionReplyReadModel { reply, reply_to })
}

pub(super) async fn unread_content_counts<C: ConnectionTrait>(
    conn: &C,
    discussions: &[RequestDiscussion],
    read_states: &BTreeMap<String, RequestDiscussionReadState>,
) -> Result<BTreeMap<String, u64>, PostgresError> {
    if discussions.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut values = Vec::with_capacity(discussions.len() * 2);
    let rows = discussions
        .iter()
        .enumerate()
        .map(|(index, discussion)| {
            let base = index * 2 + 1;
            values.push(discussion.id.clone().into());
            values.push(
                i64::try_from(
                    read_states
                        .get(&discussion.id)
                        .map(|state| state.read_through_position)
                        .unwrap_or(0),
                )
                .map_err(PostgresError::internal)?
                .into(),
            );
            Ok(format!("(${base}, ${})", base + 1))
        })
        .collect::<Result<Vec<_>, PostgresError>>()?
        .join(", ");
    let sql = format!(
        "WITH reads(discussion_id, read_position) AS (VALUES {rows}) \
         SELECT reads.discussion_id, COUNT(replies.id) AS unread_replies \
         FROM reads \
         LEFT JOIN scope_request_discussion_replies replies \
           ON replies.discussion_id = reads.discussion_id \
          AND replies.position > reads.read_position \
         GROUP BY reads.discussion_id"
    );
    let rows = conn.pg_all(sql, values).await?;
    let mut result = rows
        .into_iter()
        .map(|row| {
            let id = row.col::<String>("discussion_id")?;
            let count = row
                .col::<i64>("unread_replies")?
                .try_into()
                .map_err(PostgresError::internal)?;
            Ok((id, count))
        })
        .collect::<Result<BTreeMap<String, u64>, PostgresError>>()?;
    for discussion in discussions {
        let read_position = read_states
            .get(&discussion.id)
            .map(|state| state.read_through_position)
            .unwrap_or(0);
        if discussion.opened_position > read_position {
            *result.entry(discussion.id.clone()).or_default() += 1;
        }
    }
    Ok(result)
}

pub(super) async fn reply_by_id<C: ConnectionTrait>(
    conn: &C,
    id: &str,
) -> Result<Option<RequestDiscussionReply>, PostgresError> {
    entities::request_discussion_reply::Entity::find_by_id(id.to_string())
        .one(conn)
        .await?
        .map(entities::request_discussion_reply::Model::try_into_domain)
        .transpose()
}

pub(super) async fn reply_by_client_id<C: ConnectionTrait>(
    conn: &C,
    discussion_id: &str,
    author_user_id: &str,
    client_reply_id: &str,
) -> Result<Option<RequestDiscussionReply>, PostgresError> {
    use entities::request_discussion_reply::{Column, Entity, Model};
    Entity::find()
        .filter(Column::DiscussionId.eq(discussion_id))
        .filter(Column::AuthorUserId.eq(author_user_id))
        .filter(Column::ClientReplyId.eq(client_reply_id))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn read_states_for_user<C: ConnectionTrait>(
    conn: &C,
    discussion_ids: &[String],
    user_id: &str,
) -> Result<BTreeMap<String, RequestDiscussionReadState>, PostgresError> {
    use entities::request_discussion_read_state::{Column, Entity};
    if discussion_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    Entity::find()
        .filter(Column::DiscussionId.is_in(discussion_ids.iter().cloned()))
        .filter(Column::UserId.eq(user_id))
        .all(conn)
        .await?
        .into_iter()
        .map(|row| {
            let state = row.try_into_domain()?;
            Ok((state.discussion_id.clone(), state))
        })
        .collect()
}

pub(super) async fn read_state<C: ConnectionTrait>(
    conn: &C,
    discussion_id: &str,
    user_id: &str,
) -> Result<Option<RequestDiscussionReadState>, PostgresError> {
    entities::request_discussion_read_state::Entity::find_by_id((
        discussion_id.to_string(),
        user_id.to_string(),
    ))
    .one(conn)
    .await?
    .map(entities::request_discussion_read_state::Model::try_into_domain)
    .transpose()
}

pub(super) async fn insert_discussion<C: ConnectionTrait>(
    conn: &C,
    value: &RequestDiscussion,
) -> Result<(), PostgresError> {
    entities::request_discussion::Model::from_domain(value)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

pub(super) async fn save_discussion<C: ConnectionTrait>(
    conn: &C,
    value: &RequestDiscussion,
) -> Result<(), PostgresError> {
    use entities::request_discussion::{Column, Entity, Model};
    let row = Model::from_domain(value)?;
    let result = Entity::update_many()
        .filter(Column::Id.eq(row.id))
        .col_expr(
            Column::LastActivityPosition,
            Expr::value(row.last_activity_position),
        )
        .col_expr(Column::Status, Expr::value(row.status))
        .col_expr(Column::ResolvedAtUnix, Expr::value(row.resolved_at_unix))
        .col_expr(
            Column::ResolvedByUserId,
            Expr::value(row.resolved_by_user_id),
        )
        .col_expr(
            Column::ResolvedByGithubUserId,
            Expr::value(row.resolved_by_github_user_id),
        )
        .exec(conn)
        .await?;
    if result.rows_affected != 1 {
        return Err(PostgresError::internal_message(
            "request discussion missing during update",
        ));
    }
    Ok(())
}

pub(super) async fn insert_reply<C: ConnectionTrait>(
    conn: &C,
    value: &RequestDiscussionReply,
) -> Result<(), PostgresError> {
    entities::request_discussion_reply::Model::from_domain(value)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

pub(super) async fn save_read_state<C: ConnectionTrait>(
    conn: &C,
    value: &RequestDiscussionReadState,
) -> Result<(), PostgresError> {
    use entities::request_discussion_read_state::{Column, Entity, Model};
    let row = Model::from_domain(value)?;
    Entity::insert(row.into_active_model())
        .on_conflict(
            sea_orm::sea_query::OnConflict::columns([Column::DiscussionId, Column::UserId])
                .update_columns([Column::ReadThroughPosition, Column::UpdatedAtUnix])
                .to_owned(),
        )
        .exec(conn)
        .await?;
    Ok(())
}
