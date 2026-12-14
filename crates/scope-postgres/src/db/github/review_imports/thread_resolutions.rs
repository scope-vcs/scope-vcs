use crate::db::{
    GitHubReviewBotReconcile, RequestStore,
    repository_access::repository_access,
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::requests::{
    CODEX_REVIEW_BOT_LOGIN, OpenGitHubDiscussion, RequestDiscussion, RequestDiscussionStatus,
};
use sea_orm::{DatabaseTransaction, TransactionTrait};

#[derive(Default)]
pub struct GitHubThreadSync {
    pub open: Vec<OpenGitHubDiscussion>,
    pub pending: Vec<(String, String)>,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_thread_sync"))]
    pub async fn github_thread_sync(
        &self,
        request_id: &str,
    ) -> Result<GitHubThreadSync, PostgresError> {
        let mut sync = GitHubThreadSync::default();
        for row in self
            .db
            .pg_all(
                "SELECT d.client_discussion_id, d.github_resolution_applied, d.status,
                        d.pending_github_resolution_link_id
                   FROM scope_request_discussions d
                   JOIN scope_requests r ON r.id = d.request_id
                   LEFT JOIN scope_github_connections c ON c.repo_id = r.repo_id
                  WHERE d.request_id = $1 AND d.author_github_user_id IS NOT NULL
                    AND (d.status = 'Open' OR (c.status = 'Connected'
                         AND c.link_id = d.pending_github_resolution_link_id))
                  ORDER BY d.github_resolution_attempted_at NULLS FIRST, d.opened_position",
                [request_id.into()],
            )
            .await?
        {
            let client_id = row.col("client_discussion_id")?;
            match row.enum_col("status")? {
                RequestDiscussionStatus::Open => sync.open.push(OpenGitHubDiscussion {
                    client_discussion_id: client_id,
                    github_resolution_applied: row.col("github_resolution_applied")?,
                }),
                RequestDiscussionStatus::Resolved => {
                    sync.pending
                        .push((client_id, row.col("pending_github_resolution_link_id")?));
                }
            }
        }
        Ok(sync)
    }
}

pub(super) async fn record_github_resolution_applied(
    tx: &DatabaseTransaction,
    discussion_id: &str,
    github_status: RequestDiscussionStatus,
) -> Result<(), PostgresError> {
    tx.pg_run(
        "UPDATE scope_request_discussions SET github_resolution_applied = $2,
             pending_github_resolution_link_id = NULL WHERE id = $1",
        [
            discussion_id.into(),
            (github_status == RequestDiscussionStatus::Resolved).into(),
        ],
    )
    .await
}

pub(in crate::db) async fn queue_scope_resolution(
    tx: &DatabaseTransaction,
    discussion: &RequestDiscussion,
    maintainer: bool,
) -> Result<bool, PostgresError> {
    if discussion.github_review_comment_id().is_none() {
        return Ok(false);
    }
    let resolve = maintainer && discussion.status == RequestDiscussionStatus::Resolved;
    let queued = tx
        .pg_exec(
            "WITH changed AS (
            UPDATE scope_request_discussions d
               SET github_resolution_attempted_at = NULL, pending_github_resolution_link_id = (
                   SELECT c.link_id FROM scope_github_pull_requests p
                   JOIN scope_github_connections c ON c.repo_id = p.repo_id
                   JOIN scope_github_review_bots bot ON bot.repo_id = c.repo_id
                   JOIN scope_github_accounts author ON lower(author.login) = lower(bot.login)
                  WHERE $2 AND p.request_id = d.request_id AND c.status = 'Connected'
                    AND c.open_review_bot_pull_requests
                    AND c.github_repository_id = p.github_repository_id
                    AND c.installation_id = p.installation_id
                    AND author.github_user_id = d.author_github_user_id
                    AND author.account_type = 'Bot' AND lower(bot.login) = $3
                    AND p.intent = 'open' AND p.state = 'open')
             WHERE d.id = $1
         RETURNING d.request_id, d.pending_github_resolution_link_id)
         UPDATE scope_github_pull_requests p SET review_bots_due_at_unix = 0
           FROM changed WHERE p.request_id = changed.request_id
            AND changed.pending_github_resolution_link_id IS NOT NULL",
            [
                discussion.id.clone().into(),
                resolve.into(),
                CODEX_REVIEW_BOT_LOGIN.into(),
            ],
        )
        .await?;
    Ok(queued.rows_affected() > 0)
}

impl RequestStore {
    pub async fn sync_github_resolution<E: From<PostgresError>>(
        &self,
        reconcile: &GitHubReviewBotReconcile,
        client_id: &str,
        link_id: &str,
        github_head: &str,
        resolve: impl AsyncFnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let tx = self.db.begin().await.map_err(PostgresError::internal)?;
        let Some((request, _)) =
            super::lock_importing_request(&tx, &reconcile.request_id, link_id).await?
        else {
            return Ok(());
        };
        let Some(row) = tx
            .pg_one(
                "SELECT d.id, d.resolved_by_user_id, d.last_activity_position
                   FROM scope_request_discussions d
                   JOIN scope_requests r ON r.id = d.request_id
                   JOIN scope_request_check_evaluations e ON e.id = r.current_check_evaluation_id
                    AND e.request_id = r.id AND e.head_oid = r.head_oid
                   JOIN scope_github_pull_requests p ON p.request_id = r.id
                   JOIN scope_github_connections c ON c.repo_id = r.repo_id
                    AND c.github_repository_id = p.github_repository_id
                    AND c.installation_id = p.installation_id AND c.open_review_bot_pull_requests
                   JOIN scope_github_review_bots bot ON bot.repo_id = r.repo_id
                  WHERE d.request_id = $1 AND d.client_discussion_id = $2
                    AND d.status = 'Resolved' AND d.resolved_by_user_id IS NOT NULL
                    AND d.pending_github_resolution_link_id = $3
                    AND p.state = 'open' AND p.intent = 'open' AND p.number = $4
                    AND p.github_repository_id = $5 AND p.installation_id = $6
                    AND p.intent_head_oid = $7 AND e.tested_oid = $7
                    AND lower(bot.login) = $8
                  FOR SHARE OF p",
                [
                    request.id.clone().into(),
                    client_id.into(),
                    link_id.into(),
                    reconcile.number.to_i64("pull number")?.into(),
                    reconcile
                        .github_repository_id
                        .to_i64("repository id")?
                        .into(),
                    reconcile.installation_id.to_i64("installation id")?.into(),
                    github_head.into(),
                    CODEX_REVIEW_BOT_LOGIN.into(),
                ],
            )
            .await?
        else {
            return Ok(());
        };
        let user: String = row.col("resolved_by_user_id")?;
        let Some(repo) = repository_access(&tx, &request.repo_id, Some(&user)).await? else {
            return Ok(());
        };
        if !repo.access.is_maintainer() || !repo.can_read_view(&request.view) {
            return Ok(());
        }
        let id: String = row.col("id")?;
        tx.pg_run(
            "UPDATE scope_request_discussions SET github_resolution_attempted_at = clock_timestamp() WHERE id = $1",
            [id.clone().into()],
        ).await?;
        tx.commit().await.map_err(PostgresError::internal)?;
        resolve().await?;
        self.db
            .pg_run(
                "UPDATE scope_request_discussions d
                SET github_resolution_applied = true, pending_github_resolution_link_id = NULL
               FROM scope_github_connections c
              WHERE d.id = $1 AND d.status = 'Resolved' AND d.last_activity_position = $2
                AND d.pending_github_resolution_link_id = $3
                AND c.repo_id = $4 AND c.link_id = $3 AND c.status = 'Connected'",
                [
                    id.into(),
                    row.col::<i64>("last_activity_position")?.into(),
                    link_id.into(),
                    request.repo_id.into(),
                ],
            )
            .await?;
        Ok(())
    }
}
