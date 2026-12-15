use super::{
    RequestListRow, RequestStore,
    auth::load_users_by_ids,
    begin_metadata_read_snapshot, entities,
    repository_access::repository_access,
    request_ratings::author_standings,
    request_rows::{RequestListModel, RequestListReader},
};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::{
    account::UserAccount,
    repository::access::RepositoryAccess,
    requests::{
        AuthorRecord, AuthoredRequest, REQUEST_LIST_MAX_PAGE_SIZE, REQUEST_QUEUE_RULES,
        RequestAttention, RequestAttentionReason, RequestAttentionState, RequestClaim,
        RequestListPredicate, RequestQueueClassification, RequestQueueFacts, RequestQueuePredicate,
        RequestQueuePredicateAtom, RequestQueueSection, RequestSearch, author_record_subject,
        author_record_viewer_can_read, classify_request_queue_item, request_queue_membership,
    },
    views::Views,
};
use sea_orm::{ConnectionTrait, FromQueryResult};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};
use tracing::Instrument as _;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestQueueCursor {
    pub updated_at_unix: u64,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestQueuePageQuery<'a> {
    pub repo_id: &'a str,
    pub section: RequestQueueSection,
    pub viewer_user_id: Option<&'a str>,
    pub access: RepositoryAccess,
    pub views: &'a Views,
    pub request_views: Option<Vec<scope_domain::views::ViewId>>,
    pub search: Option<&'a RequestSearch>,
    pub after: Option<&'a RequestQueueCursor>,
    pub limit: u64,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RequestQueueRow {
    pub request: RequestListRow,
    pub author_record: Option<AuthorRecord>,
    pub attention: RequestQueueClassification,
    pub claim: Option<RequestClaim>,
    pub cursor: RequestQueueCursor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestQueueBootstrapQuery<'a> {
    pub repo_id: &'a str,
    pub viewer_user_id: Option<&'a str>,
    pub access: RepositoryAccess,
    pub views: &'a Views,
    pub request_views: Option<Vec<scope_domain::views::ViewId>>,
    pub search: Option<&'a RequestSearch>,
    pub limit: u64,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RequestQueueBootstrapPages {
    pub active: Vec<RequestQueueRow>,
    pub unclaimed: Vec<RequestQueueRow>,
    pub set_aside: Vec<RequestQueueRow>,
    pub done: Vec<RequestQueueRow>,
    pub users: BTreeMap<String, UserAccount>,
    pub next_attention_at_unix: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct RequestQueuePage {
    pub rows: Vec<RequestQueueRow>,
    pub users: BTreeMap<String, UserAccount>,
    pub next_attention_at_unix: Option<u64>,
}

#[derive(Debug, FromQueryResult)]
struct QueueModel {
    #[sea_orm(nested)]
    request: RequestListModel,
    attention_at_unix: i64,
    attention_state: Option<String>,
    attention_reason: Option<String>,
    through_activity_version: Option<i64>,
    snoozed_until_unix: Option<i64>,
    attention_updated_at_unix: Option<i64>,
    attention_revision: Option<i64>,
    claimer_user_id: Option<String>,
    claimed_at_unix: Option<i64>,
    claim_updated_at_unix: Option<i64>,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_queue_page", scope.request_queue.section = input.section.as_str()))]
    pub async fn request_queue_page(
        &self,
        input: RequestQueuePageQuery<'_>,
    ) -> Result<RequestQueuePage, PostgresError> {
        let (mut sections, users, next_attention_at_unix) =
            self.read_queue_sections(&[input]).await?;
        let rows = sections
            .pop()
            .ok_or_else(|| PostgresError::internal_message("expected one queue section"))?;
        Ok(RequestQueuePage {
            rows,
            users,
            next_attention_at_unix,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_queue_bootstrap_pages"))]
    pub async fn request_queue_bootstrap_pages(
        &self,
        input: RequestQueueBootstrapQuery<'_>,
    ) -> Result<RequestQueueBootstrapPages, PostgresError> {
        let queries = [
            RequestQueueSection::Active,
            RequestQueueSection::Unclaimed,
            RequestQueueSection::SetAside,
            RequestQueueSection::Done,
        ]
        .map(|section| RequestQueuePageQuery {
            repo_id: input.repo_id,
            section,
            viewer_user_id: input.viewer_user_id,
            access: input.access.clone(),
            views: input.views,
            request_views: input.request_views.clone(),
            search: input.search,
            after: None,
            limit: input.limit,
            now_unix: input.now_unix,
        });
        let (sections, users, next_attention_at_unix) = self.read_queue_sections(&queries).await?;
        let [active, unclaimed, set_aside, done]: [Vec<RequestQueueRow>; 4] =
            sections
                .try_into()
                .map_err(|_| PostgresError::internal_message("expected four queue sections"))?;
        Ok(RequestQueueBootstrapPages {
            active,
            unclaimed,
            set_aside,
            done,
            users,
            next_attention_at_unix,
        })
    }

    async fn read_queue_sections(
        &self,
        queries: &[RequestQueuePageQuery<'_>],
    ) -> Result<
        (
            Vec<Vec<RequestQueueRow>>,
            BTreeMap<String, UserAccount>,
            Option<u64>,
        ),
        PostgresError,
    > {
        let first = queries
            .first()
            .ok_or_else(|| PostgresError::internal_message("expected at least one section"))?;
        let sql = queue_sql(
            first.access.clone(),
            first.viewer_user_id,
            first.views,
            first.request_views.as_deref(),
        );
        let snapshot = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let mut sections = Vec::with_capacity(queries.len());
        let mut user_ids = Vec::new();
        for query in queries {
            let rows = read_queue_section_rows(&snapshot, &sql, query).await?;
            user_ids.extend(collect_queue_user_ids(&rows));
            sections.push(rows);
        }
        let users = load_users_by_ids(&snapshot, user_ids).await?;
        let next_attention_at_unix = if first.access.is_maintainer() {
            next_snooze_expiry(
                &snapshot,
                first.repo_id,
                first.viewer_user_id,
                first.now_unix,
            )
            .await?
        } else {
            None
        };
        for rows in &mut sections {
            load_author_records(&snapshot, first, rows).await?;
        }
        snapshot.commit().await?;
        Ok((sections, users, next_attention_at_unix))
    }
}

async fn read_queue_section_rows<C: ConnectionTrait>(
    conn: &C,
    sql: &str,
    input: &RequestQueuePageQuery<'_>,
) -> Result<Vec<RequestQueueRow>, PostgresError> {
    let viewer = input.viewer_user_id.map(str::to_string);
    let search = search_values(input.search);
    let after_time = input
        .after
        .map(|cursor| cursor.updated_at_unix.to_i64("queue cursor time"))
        .transpose()?;
    let after_id = input.after.map(|cursor| cursor.request_id.clone());
    let rows = conn
        .pg_model_all::<QueueModel>(
            sql.to_string(),
            [
                input.repo_id.into(),
                viewer.into(),
                input.access.is_maintainer().into(),
                search.text.into(),
                input.section.as_str().into(),
                input.now_unix.to_i64("queue time")?.into(),
                after_time.into(),
                after_id.into(),
                page_limit(input.limit)?.into(),
                search.active.into(),
                search.ask_number.into(),
                search.github_issue_number.into(),
            ],
        )
        .instrument(db_span!(
            "request_queue_rows",
            scope.request_queue.section = input.section.as_str()
        ))
        .await?;
    rows.into_iter()
        .map(|row| row.try_into_queue_row(input))
        .collect()
}

fn collect_queue_user_ids(rows: &[RequestQueueRow]) -> Vec<String> {
    let mut user_ids = Vec::with_capacity(rows.len() * 2);
    for row in rows {
        user_ids.extend(row.request.author_user_id.clone());
        user_ids.extend(
            row.claim
                .as_ref()
                .map(|claim| claim.claimer_user_id.clone()),
        );
    }
    user_ids
}

async fn load_author_records<C: ConnectionTrait>(
    conn: &C,
    input: &RequestQueuePageQuery<'_>,
    rows: &mut [RequestQueueRow],
) -> Result<(), PostgresError> {
    let subjects = rows
        .iter_mut()
        .filter_map(|row| {
            let subject = author_record_subject(
                AuthoredRequest {
                    author_user_id: row.request.author_user_id.as_deref(),
                    state: row.request.state,
                },
                &input.access,
                input.views,
            )?;
            Some((&mut row.author_record, subject))
        })
        .collect::<Vec<_>>();
    if subjects.is_empty() {
        return Ok(());
    }
    let Some(repository) = repository_access(conn, input.repo_id, input.viewer_user_id)
        .await?
        .filter(|repo| author_record_viewer_can_read(&repo.access, &repo.views))
    else {
        return Ok(());
    };
    let authors = subjects
        .iter()
        .map(|(_, subject)| subject.user_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let standings = author_standings(conn, input.repo_id, authors).await?;
    for (record, subject) in subjects {
        let standing = standings
            .get(subject.user_id)
            .ok_or_else(|| PostgresError::internal_message("author standing is missing"))?;
        let author = standing.access(&repository.record, &repository.views, subject.user_id);
        *record = subject.record(&author, standing.totals)?;
    }
    Ok(())
}

impl QueueModel {
    fn try_into_queue_row(
        self,
        input: &RequestQueuePageQuery<'_>,
    ) -> Result<RequestQueueRow, PostgresError> {
        let attention = self.attention(input.viewer_user_id)?;
        let claim = self.claim()?;
        let viewer_is_invitee = self.request.viewer_is_invitee;
        let request = self.request.try_into_read_model(RequestListReader {
            access: &input.access,
            user_id: input.viewer_user_id,
            views: input.views,
        })?;
        let classification = classify_request_queue_item(RequestQueueFacts {
            request_state: request.state,
            request_activity_version: request.activity_version,
            request_author_user_id: request.author_user_id.as_deref(),
            viewer_user_id: input.viewer_user_id,
            viewer_is_maintainer: input.access.is_maintainer(),
            viewer_is_invitee,
            attention: attention.as_ref(),
            claim: claim.as_ref(),
            now_unix: input.now_unix,
        });
        if classification.section != input.section {
            return Err(PostgresError::internal_message(
                "request queue SQL and domain classification disagree",
            ));
        }
        Ok(RequestQueueRow {
            cursor: RequestQueueCursor {
                updated_at_unix: self.attention_at_unix.to_u64("queue attention time")?,
                request_id: request.id.clone(),
            },
            request,
            author_record: None,
            attention: classification,
            claim,
        })
    }

    fn attention(
        &self,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<RequestAttention>, PostgresError> {
        let Some(state) = self.attention_state.clone() else {
            return Ok(None);
        };
        let user_id = viewer_user_id.ok_or_else(|| {
            PostgresError::internal_message("attention row is missing its viewer")
        })?;
        Ok(Some(RequestAttention {
            request_id: self.request.id.clone(),
            user_id: user_id.to_string(),
            state: entities::decode_enum::<RequestAttentionState>(state)?,
            reason: entities::decode_enum::<RequestAttentionReason>(
                self.attention_reason.clone().ok_or_else(|| {
                    PostgresError::internal_message("attention row is missing its reason")
                })?,
            )?,
            through_activity_version: self
                .through_activity_version
                .ok_or_else(|| {
                    PostgresError::internal_message("attention row is missing its checkpoint")
                })?
                .to_u64("request attention position")?,
            snoozed_until_unix: self.snoozed_until_unix.to_u64("request snooze time")?,
            updated_at_unix: self
                .attention_updated_at_unix
                .ok_or_else(|| {
                    PostgresError::internal_message("attention row is missing its update time")
                })?
                .to_u64("request attention time")?,
            revision: self
                .attention_revision
                .ok_or_else(|| {
                    PostgresError::internal_message("attention row is missing its revision")
                })?
                .to_u64("request attention revision")?,
        }))
    }

    fn claim(&self) -> Result<Option<RequestClaim>, PostgresError> {
        let Some(claimer_user_id) = self.claimer_user_id.clone() else {
            return Ok(None);
        };
        Ok(Some(RequestClaim {
            request_id: self.request.id.clone(),
            claimer_user_id,
            claimed_at_unix: self
                .claimed_at_unix
                .ok_or_else(|| {
                    PostgresError::internal_message("claim row is missing its claim time")
                })?
                .to_u64("request claim time")?,
            updated_at_unix: self
                .claim_updated_at_unix
                .ok_or_else(|| {
                    PostgresError::internal_message("claim row is missing its update time")
                })?
                .to_u64("request claim update time")?,
        }))
    }
}

fn escaped_search_pattern(value: &str) -> String {
    format!(
        "%{}%",
        value
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

pub(super) struct SearchValues {
    pub active: bool,
    pub text: Option<String>,
    pub ask_number: Option<i64>,
    pub github_issue_number: Option<i64>,
}

pub(super) fn search_values(search: Option<&RequestSearch>) -> SearchValues {
    let number = |number: Option<u64>| number.and_then(|number| i64::try_from(number).ok());
    SearchValues {
        active: search.is_some(),
        text: search
            .and_then(|search| search.text.as_deref())
            .map(escaped_search_pattern),
        ask_number: number(search.and_then(|search| search.ask_number)),
        github_issue_number: number(search.and_then(|search| search.github_issue_number)),
    }
}

pub(super) fn page_limit(limit: u64) -> Result<i64, PostgresError> {
    i64::try_from(limit.min((REQUEST_LIST_MAX_PAGE_SIZE + 1) as u64))
        .map_err(PostgresError::internal)
}

fn queue_sql(
    access: RepositoryAccess,
    viewer_user_id: Option<&str>,
    views: &Views,
    request_views: Option<&[scope_domain::views::ViewId]>,
) -> String {
    let membership = request_queue_membership(access, viewer_user_id, views);
    let membership_sql = |predicate| {
        request_visibility_sql(
            &restricted_to_request_views(predicate, request_views),
            views,
        )
    };
    let membership = format!(
        "({} OR (a.request_id IS NOT NULL AND {}))",
        membership_sql(membership.listed),
        membership_sql(membership.listed_once_attended),
    );
    QUEUE_SQL
        .replace("{queue_membership}", &membership)
        .replace(
            "{queue_placement}",
            &queue_placement_sql(QUEUE_PLACEMENT_PARAMETERS),
        )
}

pub(super) fn restricted_to_request_views<'a>(
    visible: RequestListPredicate<'a>,
    request_views: Option<&[scope_domain::views::ViewId]>,
) -> RequestListPredicate<'a> {
    match request_views {
        Some(views) => RequestListPredicate::All(vec![
            visible,
            RequestListPredicate::Any(
                views
                    .iter()
                    .cloned()
                    .map(RequestListPredicate::View)
                    .collect(),
            ),
        ]),
        None => visible,
    }
}

pub(super) fn request_visibility_sql(
    predicate: &RequestListPredicate<'_>,
    views: &Views,
) -> String {
    match predicate {
        RequestListPredicate::All(predicates) => {
            join_sql_predicates(predicates, views, " AND ", "TRUE")
        }
        RequestListPredicate::Any(predicates) => {
            join_sql_predicates(predicates, views, " OR ", "FALSE")
        }
        RequestListPredicate::View(view) if views.is_anyone(view) => "r.is_open_audience".into(),
        RequestListPredicate::View(view) => format!("r.audience = '{}'", view.as_str()),
        RequestListPredicate::Submitted => "r.submitted_at_unix IS NOT NULL".into(),
        RequestListPredicate::Unsubmitted => "(r.submitted_at_unix IS NULL \
            AND r.closed_at_unix IS NULL AND r.merged_at_unix IS NULL)"
            .into(),
        RequestListPredicate::Asked => "r.ask_number IS NOT NULL".into(),
        RequestListPredicate::Closed => "r.closed_at_unix IS NOT NULL".into(),
        RequestListPredicate::Author(_) => "r.author_user_id = $2".into(),
        RequestListPredicate::Invitee(_) => "EXISTS (
            SELECT 1 FROM scope_request_invitees visible_invitee
            WHERE visible_invitee.request_id = r.id AND visible_invitee.user_id = $2
        )"
        .into(),
    }
}

fn join_sql_predicates(
    predicates: &[RequestListPredicate<'_>],
    views: &Views,
    operator: &str,
    identity: &str,
) -> String {
    if predicates.is_empty() {
        return identity.into();
    }
    let predicates = predicates
        .iter()
        .map(|predicate| request_visibility_sql(predicate, views))
        .collect::<Vec<_>>();
    format!("({})", predicates.join(operator))
}

#[derive(Clone, Copy)]
pub(super) struct QueuePlacementParameters {
    pub(super) viewer_user_id: &'static str,
    pub(super) viewer_is_maintainer: &'static str,
    pub(super) now_unix: &'static str,
}

const QUEUE_PLACEMENT_PARAMETERS: QueuePlacementParameters = QueuePlacementParameters {
    viewer_user_id: "$2",
    viewer_is_maintainer: "$3",
    now_unix: "$6",
};

pub(super) fn queue_placement_sql(parameters: QueuePlacementParameters) -> String {
    let mut sql = String::from("CASE");
    for rule in REQUEST_QUEUE_RULES {
        #[expect(clippy::expect_used)]
        write!(
            sql,
            " WHEN {} THEN '{}'",
            queue_predicate_sql(rule.predicate(), parameters),
            rule.section().as_str()
        )
        .expect("writing to a string cannot fail");
    }
    sql.push_str(" END");
    sql
}

fn queue_predicate_sql(
    predicate: RequestQueuePredicate,
    parameters: QueuePlacementParameters,
) -> String {
    match predicate {
        RequestQueuePredicate::Atom(atom) => queue_atom_sql(atom, parameters),
        RequestQueuePredicate::All(left, right) => format!(
            "({} AND {})",
            queue_atom_sql(left, parameters),
            queue_atom_sql(right, parameters)
        ),
    }
}

fn queue_atom_sql(
    atom: RequestQueuePredicateAtom,
    QueuePlacementParameters {
        viewer_user_id: viewer,
        viewer_is_maintainer: maintainer,
        now_unix: now,
    }: QueuePlacementParameters,
) -> String {
    match atom {
        RequestQueuePredicateAtom::Terminal => {
            "closed_at_unix IS NOT NULL OR merged_at_unix IS NOT NULL".into()
        }
        RequestQueuePredicateAtom::ViewerIsMaintainer => maintainer.into(),
        RequestQueuePredicateAtom::ViewerIsNotMaintainer => format!("NOT {maintainer}"),
        RequestQueuePredicateAtom::ViewerIsAuthor => format!("author_user_id = {viewer}"),
        RequestQueuePredicateAtom::ViewerIsInvitee => "viewer_is_invitee".into(),
        RequestQueuePredicateAtom::AttentionIsWaitingOrSettled => {
            "attention_state IN ('waiting', 'settled')".into()
        }
        RequestQueuePredicateAtom::AttentionIsActive => "attention_state = 'active'".into(),
        RequestQueuePredicateAtom::SnoozedAfterNow => {
            format!("attention_state = 'snoozed' AND snoozed_until_unix > {now}")
        }
        RequestQueuePredicateAtom::SnoozedAtOrBeforeNow => {
            format!("attention_state = 'snoozed' AND snoozed_until_unix <= {now}")
        }
        RequestQueuePredicateAtom::ClaimedByViewer => format!("claimer_user_id = {viewer}"),
        RequestQueuePredicateAtom::ClaimedByOther => {
            format!("claimer_user_id IS NOT NULL AND claimer_user_id <> {viewer}")
        }
        RequestQueuePredicateAtom::RequestIsOpen => {
            "submitted_at_unix IS NOT NULL AND closed_at_unix IS NULL AND merged_at_unix IS NULL"
                .into()
        }
        RequestQueuePredicateAtom::Always => "TRUE".into(),
    }
}

#[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "next_snooze_expiry"))]
async fn next_snooze_expiry<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    viewer_user_id: Option<&str>,
    now_unix: u64,
) -> Result<Option<u64>, PostgresError> {
    let Some(viewer_user_id) = viewer_user_id else {
        return Ok(None);
    };
    let result = conn
        .pg_scalar::<Option<i64>>(
            "SELECT MIN(a.snoozed_until_unix) AS next_attention_at_unix
         FROM scope_request_attention_states a
         JOIN scope_requests r ON r.id = a.request_id
         WHERE r.repo_id = $1 AND a.user_id = $2 AND a.state = 'snoozed'
           AND a.snoozed_until_unix > $3
           AND r.closed_at_unix IS NULL AND r.merged_at_unix IS NULL",
            [
                repo_id.into(),
                viewer_user_id.into(),
                now_unix.to_i64("queue time")?.into(),
            ],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("snooze expiry query returned no row"))?;
    result.to_u64("request snooze time")
}

const QUEUE_SQL: &str = r#"
WITH facts AS (
    SELECT r.id, r.name, r.ask_number, r.title, r.author_user_id, r.author_role, r.audience,
        r.head_oid, r.base_kind, r.review_base_oid, r.parent_request_id, r.parent_revision_id, r.parent_head_oid, r.base_version, r.main_ancestor_oid, r.stack_status, r.stack_depth, r.pushed_at_unix, r.submitted_at_unix, r.closed_at_unix, r.merged_at_unix,
        r.created_at_unix, r.updated_at_unix, r.activity_version, r.pushed_at_unix IS NOT NULL AS has_pushed_head,
        r.ask_number IS NOT NULL AND r.pushed_at_unix IS NULL AS awaits_change,
        GREATEST(r.updated_at_unix,
            CASE WHEN $3 THEN COALESCE(a.updated_at_unix, 0) ELSE 0 END,
            CASE WHEN $3 AND a.state = 'snoozed' AND a.snoozed_until_unix <= $6
                THEN a.snoozed_until_unix ELSE 0 END
        ) AS attention_at_unix,
        EXISTS (
            SELECT 1 FROM scope_request_invitees i
            WHERE i.request_id = r.id AND i.user_id = $2
        ) AS viewer_is_invitee,
        a.state AS attention_state, a.reason AS attention_reason,
        a.through_activity_version, a.snoozed_until_unix,
        a.updated_at_unix AS attention_updated_at_unix,
        a.revision AS attention_revision,
        c.claimer_user_id, c.claimed_at_unix,
        c.updated_at_unix AS claim_updated_at_unix
    FROM scope_requests r
    LEFT JOIN scope_request_attention_states a
        ON a.request_id = r.id AND a.user_id = $2
    LEFT JOIN scope_request_claims c ON c.request_id = r.id
    WHERE r.repo_id = $1
      AND {queue_membership}
      AND (
        NOT $10::boolean
        OR r.ask_number = $11::bigint
        OR r.github_issue_number = $12::bigint
        OR (r.ask_number IS NULL AND r.name ILIKE regexp_replace($4::text, '\s+', '-', 'g') ESCAPE '\')
        OR r.title ILIKE $4::text ESCAPE '\'
        OR r.description_markdown ILIKE $4::text ESCAPE '\'
        OR r.ask_text_markdown ILIKE $4::text ESCAPE '\'
      )
), classified AS (
    SELECT facts.*, {queue_placement} AS queue_section
    FROM facts
)
SELECT id, name, ask_number, title, author_user_id, author_role, audience, head_oid, base_kind, review_base_oid, parent_request_id, parent_revision_id, parent_head_oid, base_version, main_ancestor_oid, stack_status, stack_depth,
    pushed_at_unix, submitted_at_unix, closed_at_unix, merged_at_unix, created_at_unix, updated_at_unix,
    activity_version, attention_at_unix, has_pushed_head, awaits_change, viewer_is_invitee,
    attention_state,
    attention_reason, through_activity_version, snoozed_until_unix,
    attention_updated_at_unix, attention_revision, claimer_user_id, claimed_at_unix,
    claim_updated_at_unix
FROM classified
WHERE queue_section = $5
  AND ($7::bigint IS NULL OR attention_at_unix < $7 OR (attention_at_unix = $7 AND id > $8))
ORDER BY attention_at_unix DESC, id ASC
LIMIT $9
"#;
