use super::queue_github_branch_deletion;
use crate::db::github::{
    connections::repository_github_connection,
    pull_requests::{github_pull_request, lock_carriers_for_batch, requeue_carrier},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::request_rows::request_by_id;
use crate::{
    db::{RequestStore, integer_columns::u64_to_i64},
    error::PostgresError,
};
use scope_domain::requests::{
    PublishedMergeEffect, Request, RequestCarrierFacts, published_merge_effect,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "terminal_requests_with_pushed_branches"))]
    pub async fn terminal_requests_with_pushed_branches(
        &self,
        repo_id: &str,
        github_repository_id: u64,
    ) -> Result<Vec<Request>, PostgresError> {
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT request.id FROM scope_requests request
                  WHERE request.repo_id = $1
                    AND (request.merged_at_unix IS NOT NULL OR request.closed_at_unix IS NOT NULL)
                    AND (SELECT latest.kind = 'push' AND latest.github_repository_id = $2
                           FROM scope_github_pushes latest
                          WHERE latest.request_id = request.id
                          ORDER BY latest.sequence DESC
                          LIMIT 1)
                  ORDER BY request.id",
                [
                    repo_id.into(),
                    u64_to_i64(github_repository_id, "GitHub repository id")?.into(),
                ],
            ))
            .await?;
        let mut requests = Vec::with_capacity(rows.len());
        for row in rows {
            let request_id: String = row.try_get("", "id")?;
            if let Some(request) = request_by_id(self.db.as_ref(), &request_id).await? {
                requests.push(request);
            }
        }
        Ok(requests)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "release_published_merges"))]
    pub async fn release_published_merges(
        &self,
        repo_id: &str,
        request_ids: &[String],
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
        lock_carriers_for_batch(&tx, repo_id, &request_ids.iter().cloned().collect()).await?;
        let connection = repository_github_connection(&tx, repo_id).await?;
        for request_id in request_ids {
            let Some(request) = request_by_id(&tx, request_id).await? else {
                continue;
            };
            let carrier = github_pull_request(&tx, request_id).await?;
            match published_merge_effect(
                &request,
                RequestCarrierFacts {
                    connection: connection.as_ref(),
                    pull_request: carrier.as_ref(),
                },
            ) {
                PublishedMergeEffect::DeleteGitHubBranch => {
                    queue_github_branch_deletion(&tx, repo_id, request_id, now_unix).await?;
                }
                PublishedMergeEffect::AwaitCarrierLookup => {}
                PublishedMergeEffect::AwaitCarrierMerge => {
                    requeue_carrier(&tx, request_id, now_unix).await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }
}
