use super::{
    RequestStore, entities,
    integer_columns::i64_to_u64,
    joined_rows::{joined, prefixed_columns},
    request_access::{ensure_user_exists, lock_request_repository},
};
use crate::error::PostgresError;
use scope_domain::{
    repository::{
        RepoRecord,
        access::{RepositoryAccess, repository_access_for_user_id},
        collaboration::RepositoryMemberPermissions,
    },
    requests::{
        AUTHOR_OUTCOME_RULES, AUTHOR_RECORD_COUNTS, AuthorRecordTotals, AuthorRequestCondition,
        AuthorRequestFact, CreateRequestRatingInput, RequestRating, create_request_rating,
    },
    views::Views,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, FromQueryResult,
    IntoActiveModel, QueryFilter, QueryOrder, Statement, TransactionTrait,
};
use std::collections::HashMap;

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_ratings"))]
    pub async fn request_ratings(
        &self,
        request_id: &str,
    ) -> Result<Vec<RequestRating>, PostgresError> {
        ratings_for_request(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "create_request_rating"))]
    pub async fn create_request_rating(
        &self,
        input: CreateRequestRatingInput,
    ) -> Result<RequestRating, PostgresError> {
        let tx = self.db.begin().await?;
        let (_repo, request) =
            lock_request_repository(&tx, &input.request_id, &input.actor_user_id).await?;
        ensure_user_exists(&tx, &input.actor_user_id).await?;
        let ratings = ratings_for_request(&tx, &request.id).await?;
        let rating = create_request_rating(&request, &ratings, input)?;
        entities::request_rating::Model::from_domain(&rating)?
            .into_active_model()
            .insert(&tx)
            .await?;
        tx.commit().await?;
        Ok(rating)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuthorStanding {
    permissions: Option<RepositoryMemberPermissions>,
    pub totals: AuthorRecordTotals,
}

impl AuthorStanding {
    pub(super) fn access(
        &self,
        repository: &RepoRecord,
        views: &Views,
        author_user_id: &str,
    ) -> RepositoryAccess {
        repository_access_for_user_id(
            &repository.owner_user_id,
            repository.lifecycle_state,
            self.permissions.clone(),
            author_user_id,
            views,
        )
    }
}

#[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "author_standings"))]
pub(super) async fn author_standings<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    author_user_ids: Vec<String>,
) -> Result<HashMap<String, AuthorStanding>, PostgresError> {
    let outcome_counts = AUTHOR_OUTCOME_RULES
        .iter()
        .enumerate()
        .map(|(index, (_, when))| {
            format!(
                "COUNT(*) FILTER (WHERE {}) AS outcome_{index}",
                conditions_sql(when)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let rows = conn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT author.user_id AS author_user_id, {}, totals.*
                 FROM unnest($2::text[]) AS author(user_id)
                 LEFT JOIN scope_repository_members member
                        ON member.repo_id = $1 AND member.user_id = author.user_id
                 CROSS JOIN LATERAL (
                     SELECT {outcome_counts},
                            COALESCE(SUM(ratings.score), 0) AS rating_score_sum,
                            COUNT(ratings.id) AS rating_count
                     FROM scope_requests requests
                     LEFT JOIN scope_request_ratings ratings
                            ON ratings.request_id = requests.id
                           AND ratings.subject_user_id = requests.author_user_id
                     WHERE requests.repo_id = $1
                       AND requests.author_user_id = author.user_id
                       AND {}
                 ) totals",
                prefixed_columns::<entities::repository_member::Column>("member", "m_"),
                conditions_sql(&AUTHOR_RECORD_COUNTS)
            ),
            [repo_id.into(), author_user_ids.into()],
        ))
        .await?;
    rows.into_iter()
        .map(|row| {
            let count = |column: &str| i64_to_u64(row.try_get("", column)?, column);
            let mut totals = AuthorRecordTotals {
                rating_score_sum: count("rating_score_sum")?,
                rating_count: count("rating_count")?,
                ..AuthorRecordTotals::default()
            };
            for (index, (outcome, _)) in AUTHOR_OUTCOME_RULES.iter().enumerate() {
                totals.count(*outcome, count(&format!("outcome_{index}"))?);
            }
            let permissions = if joined(&row, "m_repo_id")? {
                Some(
                    entities::repository_member::Model::from_query_result(&row, "m_")?
                        .try_into_domain()?
                        .permissions,
                )
            } else {
                None
            };
            Ok((
                row.try_get::<String>("", "author_user_id")?,
                AuthorStanding {
                    permissions,
                    totals,
                },
            ))
        })
        .collect()
}

fn conditions_sql(conditions: &[AuthorRequestCondition]) -> String {
    conditions
        .iter()
        .map(|condition| {
            let fact = match condition.fact {
                AuthorRequestFact::Submitted => "requests.submitted_at_unix IS NOT NULL",
                AuthorRequestFact::Merged => "requests.merged_at_unix IS NOT NULL",
                AuthorRequestFact::MergedByAuthor => {
                    "requests.merged_by_user_id IS NOT DISTINCT FROM requests.author_user_id"
                }
                AuthorRequestFact::Closed => "requests.closed_at_unix IS NOT NULL",
                AuthorRequestFact::ClosedByAuthor => {
                    "requests.closed_by_user_id IS NOT DISTINCT FROM requests.author_user_id"
                }
            };
            if condition.holds {
                format!("({fact})")
            } else {
                format!("NOT ({fact})")
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

async fn ratings_for_request<C>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestRating>, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    entities::request_rating::Entity::find()
        .filter(entities::request_rating::Column::RequestId.eq(request_id))
        .order_by_asc(entities::request_rating::Column::CreatedAtUnix)
        .order_by_asc(entities::request_rating::Column::Id)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_rating::Model::try_into_domain)
        .collect()
}
