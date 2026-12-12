use crate::db::{integer_columns::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::{
    github::connection::GitHubConnection,
    requests::{GitHubBranch, GitHubPushDestination},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};

pub(super) async fn invalidate_request_check_destinations<C: ConnectionTrait>(
    conn: &C,
    connection: &GitHubConnection,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "UPDATE scope_requests request SET current_check_evaluation_id = NULL
         FROM scope_request_check_evaluations evaluation
         WHERE request.repo_id = $1
           AND request.current_check_evaluation_id = evaluation.id
           AND request.merged_at_unix IS NULL AND request.closed_at_unix IS NULL
           AND evaluation.github_repository_id IS DISTINCT FROM $2",
        [
            connection.repository_id.clone().into(),
            connection
                .github_repository_id
                .to_i64("GitHub repository id")?
                .into(),
        ],
    )
    .await
}

pub(super) async fn requeue_started_github_evaluations(
    conn: &DatabaseTransaction,
    connection: &GitHubConnection,
) -> Result<(), PostgresError> {
    let rows = conn
        .pg_all(
            r#"
            SELECT evaluation.request_id, evaluation.tested_oid
              FROM scope_request_check_evaluations evaluation
              JOIN scope_requests request
                ON request.id = evaluation.request_id
               AND request.current_check_evaluation_id = evaluation.id
             WHERE request.repo_id = $1
               AND request.merged_at_unix IS NULL
               AND request.closed_at_unix IS NULL
               AND evaluation.state = 'started'
               AND evaluation.github_repository_id = $2
               AND jsonb_array_length(evaluation.checks) > 0
             ORDER BY evaluation.request_id
            "#,
            [
                connection.repository_id.clone().into(),
                connection
                    .github_repository_id
                    .to_i64("GitHub repository id")?
                    .into(),
            ],
        )
        .await?;
    let destination = GitHubPushDestination::of(connection);
    for row in rows {
        let request_id: String = row.col("request_id")?;
        let tested_oid: String = row.col("tested_oid")?;
        super::super::pushes::queue_github_push(
            conn,
            &connection.repository_id,
            &GitHubBranch::Request(request_id),
            Some(&tested_oid),
            &destination,
            connection.connected_at_unix,
        )
        .await?;
    }
    Ok(())
}
