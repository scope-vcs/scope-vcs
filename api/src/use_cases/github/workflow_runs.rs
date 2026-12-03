use crate::after_commit::AfterCommit;
use crate::{error::ApiError, state::AppState};
use scope_domain::{
    github::{connection::GitHubConnection, workflow_runs::GitHubWorkflowRun},
    requests::{GitHubCheckConclusion, github_retry_at},
};
use scope_postgres::db::GitHubWorkflowRunReadJob;
use scope_product_analytics::ProductEvent;

const READ_BATCH_SIZE: u64 = 20;
const READ_LEASE_SECS: u64 = 5 * 60;

pub(crate) async fn refresh_workflow_run_for_delivery(
    state: &AppState,
    github_repository_id: u64,
    run_id: u64,
    now_unix: u64,
) -> Result<(), ApiError> {
    let repositories = state.metadata.repositories();
    let Some(connection) = repositories
        .github_connection_for_github_repository(github_repository_id)
        .await?
    else {
        return Ok(());
    };
    repositories
        .queue_github_workflow_run_read(
            &connection.repository_id,
            github_repository_id,
            run_id,
            now_unix,
        )
        .await?;
    let job = GitHubWorkflowRunReadJob {
        repo_id: connection.repository_id.clone(),
        github_repository_id,
        github_run_id: run_id,
        attempts: 0,
    };
    match read_workflow_run(state, &connection, run_id, now_unix).await {
        Ok(()) => Ok(repositories
            .finish_github_workflow_run_read(&job, None)
            .await?),
        Err(error) => {
            tracing::warn!(
                github_repository_id,
                run_id,
                error = %error.operator_diagnostic(),
                "reading a GitHub workflow run for a delivery failed; it is read again later"
            );
            Ok(())
        }
    }
}

pub(crate) async fn retry_github_workflow_run_reads_once(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let repositories = state.metadata.repositories();
    let jobs = repositories
        .claim_due_github_workflow_run_reads(
            now_unix,
            now_unix.saturating_add(READ_LEASE_SECS),
            READ_BATCH_SIZE,
        )
        .await?;
    let mut answered = 0;
    for job in jobs {
        let connection = repositories
            .github_connection(&job.repo_id)
            .await?
            .filter(|connection| connection.is_connected_to(job.github_repository_id));
        let retry_at = match connection {
            None => None,
            Some(connection) => {
                match read_workflow_run(state, &connection, job.github_run_id, now_unix).await {
                    Ok(()) => {
                        answered += 1;
                        None
                    }
                    Err(error) => {
                        let retry_at = github_retry_at(job.attempts, now_unix);
                        tracing::warn!(
                            run_id = job.github_run_id,
                            attempts = job.attempts,
                            gives_up = retry_at.is_none(),
                            error = %error.operator_diagnostic(),
                            "reading a GitHub workflow run failed"
                        );
                        retry_at
                    }
                }
            }
        };
        repositories
            .finish_github_workflow_run_read(&job, retry_at)
            .await?;
    }
    Ok(answered)
}

async fn read_workflow_run(
    state: &AppState,
    connection: &GitHubConnection,
    run_id: u64,
    now_unix: u64,
) -> Result<(), ApiError> {
    let Some(run) = state
        .github_app()?
        .workflow_run(
            connection.installation_id,
            &connection.github_full_name,
            run_id,
        )
        .await?
    else {
        return Ok(());
    };
    save_runs(state, connection, &[run], now_unix).await
}

async fn save_runs(
    state: &AppState,
    connection: &GitHubConnection,
    runs: &[GitHubWorkflowRun],
    now_unix: u64,
) -> Result<(), ApiError> {
    let repositories = state.metadata.repositories();
    let mut completed = Vec::new();
    for run in runs {
        let previous = if run.is_completed() {
            repositories
                .github_workflow_run(
                    &connection.repository_id,
                    connection.github_repository_id,
                    run.github_run_id,
                )
                .await?
                .map(|detail| detail.read.run)
        } else {
            None
        };
        repositories
            .save_github_workflow_run(
                &connection.repository_id,
                connection.github_repository_id,
                run,
                now_unix,
            )
            .await?;
        if newly_completed(previous.as_ref(), run, now_unix) {
            completed.push(run.conclusion);
        }
    }
    if runs.is_empty() {
        return Ok(());
    }
    if let Some(incarnation) = state
        .repository_incarnation(&connection.repository_id)
        .await?
    {
        state.after_commit(
            completed
                .into_iter()
                .map(|conclusion| {
                    AfterCommit::Analytics(ProductEvent::github_workflow_run_completed(
                        incarnation.incarnation_id(),
                        conclusion_name(conclusion),
                    ))
                })
                .chain(std::iter::once(AfterCommit::github_workflow_runs(
                    &incarnation,
                ))),
        );
    }
    Ok(())
}

fn newly_completed(
    previous: Option<&GitHubWorkflowRun>,
    run: &GitHubWorkflowRun,
    now_unix: u64,
) -> bool {
    run.is_completed()
        && !run.retention_over(now_unix)
        && previous.is_none_or(|previous| {
            previous.progress() < run.progress()
                && !(previous.is_completed() && previous.run_attempt == run.run_attempt)
        })
}

fn conclusion_name(conclusion: Option<GitHubCheckConclusion>) -> &'static str {
    match conclusion {
        None => "unknown",
        Some(GitHubCheckConclusion::Success) => "success",
        Some(GitHubCheckConclusion::Neutral) => "neutral",
        Some(GitHubCheckConclusion::Skipped) => "skipped",
        Some(GitHubCheckConclusion::Failure) => "failure",
        Some(GitHubCheckConclusion::Cancelled) => "cancelled",
        Some(GitHubCheckConclusion::TimedOut) => "timed_out",
        Some(GitHubCheckConclusion::ActionRequired) => "action_required",
        Some(GitHubCheckConclusion::Stale) => "stale",
        Some(GitHubCheckConclusion::StartupFailure) => "startup_failure",
    }
}

pub(crate) async fn publish(
    state: &AppState,
    connection: &GitHubConnection,
) -> Result<(), ApiError> {
    if let Some(incarnation) = state
        .repository_incarnation(&connection.repository_id)
        .await?
    {
        state.after_commit([AfterCommit::github_workflow_runs(&incarnation)]);
    }
    Ok(())
}
