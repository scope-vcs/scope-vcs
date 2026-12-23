pub(crate) mod check_results;
pub(crate) mod checks;
pub(crate) mod issue_imports;
pub(crate) mod job_logs;
pub(crate) mod main_sync;
pub(crate) mod pull_requests;
pub(crate) mod pushes;
pub(crate) mod review_bot_statuses;
pub(crate) mod review_imports;
pub(crate) mod run_imports;
pub(crate) mod webhook_deliveries;
pub(crate) mod workflow_jobs;
pub(crate) mod workflow_runs;

use crate::state::AppState;
use scope_domain::github::connection::GitHubConnection;
use scope_postgres::error::PostgresError;

pub(crate) async fn connected_github(
    state: &AppState,
    repo_id: &str,
    github_repository_id: u64,
) -> Result<Option<GitHubConnection>, PostgresError> {
    let repositories = state.metadata.repositories();
    Ok(repositories
        .github_connection(repo_id)
        .await?
        .filter(|connection| connection.is_connected_to(github_repository_id)))
}
