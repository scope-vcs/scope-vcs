use super::{
    RequestStore,
    auth::load_users_by_ids,
    begin_metadata_read_snapshot,
    request_discussion_actors::github_accounts_by_ids,
    request_queue::{
        QueuePlacementParameters, escaped_search_pattern, queue_placement_sql,
        request_visibility_sql, restricted_to_request_views,
    },
};
use crate::{
    db::integer_columns::{i64_to_u64, u64_to_i64},
    error::PostgresError,
};
use scope_domain::{
    account::UserAccount,
    github::account::GitHubAccount,
    requests::{
        REQUEST_BACKLOG_HIDDEN_QUEUE_SECTION, REQUEST_LIST_MAX_PAGE_SIZE, RequestAskOrigin,
        RequestBacklogSort, RequestBacklogWorking, RequestResolutionRollup, RequestSearch,
        RequestViewer, request_ask_handle, request_backlog_predicate, request_list_predicate,
    },
    views::{ViewId, Views},
};
use sea_orm::{DatabaseBackend, FromQueryResult, Statement, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestBacklogCursor {
    pub asked_at_unix: u64,
    pub ask_number: u64,
}

#[derive(Clone, Debug)]
pub struct RequestBacklogPageQuery<'a> {
    pub repo_id: &'a str,
    pub viewer: &'a RequestViewer<'a>,
    pub views: &'a Views,
    pub request_views: Option<Vec<ViewId>>,
    pub search: Option<&'a RequestSearch>,
    pub working: RequestBacklogWorking,
    pub sort: RequestBacklogSort,
    pub after: Option<&'a RequestBacklogCursor>,
    pub limit: u64,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestBacklogRow {
    pub request_id: String,
    pub handle: String,
    pub ask_number: u64,
    pub title: String,
    pub view: ViewId,
    pub origin: RequestAskOrigin,
    pub asked_at_unix: u64,
    pub worker_user_id: Option<String>,
    pub message_count: u64,
    pub resolution: RequestResolutionRollup,
}

impl RequestBacklogRow {
    pub fn cursor(&self) -> RequestBacklogCursor {
        RequestBacklogCursor {
            asked_at_unix: self.asked_at_unix,
            ask_number: self.ask_number,
        }
    }

    pub fn asker_user_id(&self) -> Option<&str> {
        match &self.origin {
            RequestAskOrigin::Native { asker_user_id } => asker_user_id.as_deref(),
            RequestAskOrigin::GitHubIssue { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RequestBacklogPage {
    pub rows: Vec<RequestBacklogRow>,
    pub users: BTreeMap<String, UserAccount>,
    pub github_askers: BTreeMap<u64, GitHubAccount>,
    pub total: u64,
}

#[derive(Debug, FromQueryResult)]
struct BacklogModel {
    id: String,
    title: String,
    audience: String,
    author_user_id: Option<String>,
    ask_number: i64,
    asker_user_id: Option<String>,
    asker_github_user_id: Option<i64>,
    github_issue_number: Option<i64>,
    ask_source_url: Option<String>,
    asked_at_unix: i64,
    message_count: i64,
}

#[derive(Debug, FromQueryResult)]
struct ResolutionModel {
    request_id: String,
    total: i64,
    merged: i64,
    open: i64,
}

#[derive(Debug, FromQueryResult)]
struct BacklogTotal {
    total: i64,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_backlog_page"))]
    pub async fn request_backlog_page(
        &self,
        input: RequestBacklogPageQuery<'_>,
    ) -> Result<RequestBacklogPage, PostgresError> {
        let matching = BACKLOG_MATCH_SQL
            .replace(
                "{backlog_membership}",
                &request_visibility_sql(
                    &restricted_to_request_views(
                        request_backlog_predicate(input.viewer, input.views),
                        input.request_views.as_deref(),
                    ),
                    input.views,
                ),
            )
            .replace(
                "{queue_placement}",
                &queue_placement_sql(QueuePlacementParameters {
                    viewer_user_id: "$2::text",
                    viewer_is_maintainer: "$8::boolean",
                    now_unix: "$9::bigint",
                }),
            )
            .replace(
                "{hidden_section}",
                REQUEST_BACKLOG_HIDDEN_QUEUE_SECTION.as_str(),
            );
        let matched_by: [Value; 9] = [
            input.repo_id.into(),
            input.viewer.user_id.map(str::to_string).into(),
            working_name(input.working).into(),
            input.search.is_some().into(),
            input
                .search
                .and_then(|search| search.github_issue_number)
                .and_then(|number| i64::try_from(number).ok())
                .into(),
            input
                .search
                .and_then(|search| search.text.as_deref())
                .map(escaped_search_pattern)
                .into(),
            input
                .search
                .and_then(|search| search.ask_number)
                .and_then(|number| i64::try_from(number).ok())
                .into(),
            input.viewer.access.is_maintainer().into(),
            u64_to_i64(input.now_unix, "backlog time")?.into(),
        ];
        let (after, order) = match input.sort {
            RequestBacklogSort::Oldest => (">", "ASC"),
            RequestBacklogSort::Newest => ("<", "DESC"),
        };
        let page_sql = BACKLOG_PAGE_SQL
            .replace("{matching}", &matching)
            .replace("{after}", after)
            .replace("{order}", order);
        let limit = input.limit.min((REQUEST_LIST_MAX_PAGE_SIZE + 1) as u64);
        let paged_by: [Value; 3] = [
            input
                .after
                .map(|cursor| u64_to_i64(cursor.asked_at_unix, "backlog cursor time"))
                .transpose()?
                .into(),
            input
                .after
                .map(|cursor| u64_to_i64(cursor.ask_number, "backlog cursor ask number"))
                .transpose()?
                .into(),
            i64::try_from(limit)
                .map_err(PostgresError::internal)?
                .into(),
        ];
        let snapshot = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let total = BacklogTotal::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!("SELECT count(*) AS total {matching}"),
            matched_by.clone(),
        ))
        .one(&snapshot)
        .await?
        .ok_or_else(|| PostgresError::internal_message("backlog count returned no row"))?
        .total;
        let rows = BacklogModel::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            page_sql,
            matched_by.into_iter().chain(paged_by),
        ))
        .all(&snapshot)
        .await?
        .into_iter()
        .map(BacklogModel::try_into_row)
        .collect::<Result<Vec<_>, _>>()?;
        let mut resolutions = resolution_rollups(
            &snapshot,
            input.repo_id,
            input.viewer,
            input.views,
            rows.iter().map(|row| row.request_id.as_str()),
        )
        .await?;
        let rows = rows
            .into_iter()
            .map(|mut row| {
                row.resolution = resolutions.remove(&row.request_id).unwrap_or_default();
                row
            })
            .collect::<Vec<_>>();
        let users = load_users_by_ids(
            &snapshot,
            rows.iter().flat_map(|row| {
                row.worker_user_id
                    .iter()
                    .chain(row.asker_user_id().map(str::to_string).as_ref())
                    .cloned()
                    .collect::<Vec<_>>()
            }),
        )
        .await?;
        let github_askers = github_accounts_by_ids(
            &snapshot,
            rows.iter()
                .filter_map(|row| match &row.origin {
                    RequestAskOrigin::GitHubIssue {
                        github_account_id, ..
                    } => Some(*github_account_id),
                    RequestAskOrigin::Native { .. } => None,
                })
                .collect(),
        )
        .await?;
        snapshot.commit().await?;
        Ok(RequestBacklogPage {
            rows,
            users,
            github_askers,
            total: i64_to_u64(total, "backlog total")?,
        })
    }
}

impl BacklogModel {
    fn try_into_row(self) -> Result<RequestBacklogRow, PostgresError> {
        let origin = match (
            self.asker_github_user_id,
            self.github_issue_number,
            self.ask_source_url,
        ) {
            (None, None, None) => RequestAskOrigin::Native {
                asker_user_id: self.asker_user_id,
            },
            (Some(account_id), Some(issue_number), Some(source_url)) => {
                RequestAskOrigin::GitHubIssue {
                    github_account_id: i64_to_u64(account_id, "GitHub account id")?,
                    github_issue_number: i64_to_u64(issue_number, "GitHub issue number")?,
                    source_url,
                }
            }
            _ => {
                return Err(PostgresError::internal_message(
                    "backlog ask origin columns are incomplete",
                ));
            }
        };
        let ask_number = i64_to_u64(self.ask_number, "request ask number")?;
        Ok(RequestBacklogRow {
            request_id: self.id,
            handle: request_ask_handle(ask_number),
            ask_number,
            title: self.title,
            view: ViewId::parse(&self.audience).map_err(PostgresError::internal)?,
            origin,
            asked_at_unix: i64_to_u64(self.asked_at_unix, "ask time")?,
            worker_user_id: self.author_user_id,
            message_count: i64_to_u64(self.message_count, "request message count")?,
            resolution: RequestResolutionRollup::default(),
        })
    }
}

async fn resolution_rollups<'a, C: sea_orm::ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    viewer: &RequestViewer<'_>,
    views: &Views,
    request_ids: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<String, RequestResolutionRollup>, PostgresError> {
    let request_ids = request_ids.collect::<Vec<_>>();
    if request_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let sql = RESOLUTION_SQL.replace(
        "{resolving_visibility}",
        &request_visibility_sql(
            &request_list_predicate(viewer.access.clone(), viewer.user_id, views),
            views,
        ),
    );
    ResolutionModel::find_by_statement(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        sql,
        [
            repo_id.into(),
            viewer.user_id.map(str::to_string).into(),
            serde_json::json!(request_ids).into(),
        ],
    ))
    .all(conn)
    .await?
    .into_iter()
    .map(|model| {
        Ok((
            model.request_id,
            RequestResolutionRollup {
                total: i64_to_u64(model.total, "resolving request count")?,
                merged: i64_to_u64(model.merged, "merged resolving request count")?,
                open: i64_to_u64(model.open, "open resolving request count")?,
            },
        ))
    })
    .collect()
}

fn working_name(working: RequestBacklogWorking) -> &'static str {
    match working {
        RequestBacklogWorking::Anyone => "anyone",
        RequestBacklogWorking::Nobody => "nobody",
        RequestBacklogWorking::Me => "me",
    }
}

const BACKLOG_MATCH_SQL: &str = r#"
FROM (
    SELECT r.*, a.state AS attention_state, a.snoozed_until_unix, c.claimer_user_id,
        EXISTS (
            SELECT 1 FROM scope_request_invitees i
            WHERE i.request_id = r.id AND i.user_id = $2::text
        ) AS viewer_is_invitee
    FROM scope_requests r
    LEFT JOIN scope_request_attention_states a ON a.request_id = r.id AND a.user_id = $2::text
    LEFT JOIN scope_request_claims c ON c.request_id = r.id
    WHERE r.repo_id = $1
) r
WHERE {backlog_membership}
  AND {queue_placement} <> '{hidden_section}'
  AND CASE $3::text
        WHEN 'nobody' THEN r.author_user_id IS NULL
        WHEN 'me' THEN r.author_user_id = $2::text
        ELSE TRUE
      END
  AND (
    NOT $4::boolean
    OR r.github_issue_number = $5::bigint
    OR r.ask_number = $7::bigint
    OR r.title ILIKE $6::text ESCAPE '\'
    OR r.ask_text_markdown ILIKE $6::text ESCAPE '\'
  )
"#;

const BACKLOG_PAGE_SQL: &str = r#"
SELECT r.id, r.title, r.audience, r.author_user_id, r.ask_number, r.asker_user_id,
    r.asker_github_user_id, r.github_issue_number, r.ask_source_url, r.asked_at_unix,
    (SELECT count(*) FROM scope_request_discussions d WHERE d.request_id = r.id)
    + (SELECT count(*) FROM scope_request_discussion_replies reply
       JOIN scope_request_discussions d ON d.id = reply.discussion_id
       WHERE d.request_id = r.id) AS message_count
{matching}
  AND (
    $10::bigint IS NULL
    OR (r.asked_at_unix, r.ask_number) {after} ($10::bigint, $11::bigint)
  )
ORDER BY r.asked_at_unix {order}, r.ask_number {order}
LIMIT $12
"#;

const RESOLUTION_SQL: &str = r#"
SELECT link.resolved_request_id AS request_id,
    count(*) AS total,
    count(*) FILTER (WHERE r.merged_at_unix IS NOT NULL) AS merged,
    count(*) FILTER (WHERE r.merged_at_unix IS NULL AND r.closed_at_unix IS NULL) AS open
FROM scope_request_links link
JOIN scope_requests r ON r.id = link.resolving_request_id
WHERE r.repo_id = $1
  AND link.resolved_request_id IN (SELECT jsonb_array_elements_text($3::jsonb))
  AND {resolving_visibility}
GROUP BY link.resolved_request_id
"#;

#[cfg(test)]
mod tests;
