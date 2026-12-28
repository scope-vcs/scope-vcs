use super::super::{
    requests::visible_request_change,
    responses::{
        GitHubWorkflowJobLogResponse, GitHubWorkflowRunDetailResponse,
        github_workflow_job_response, github_workflow_run_response,
    },
};
use crate::{
    auth::Viewer,
    error::ApiError,
    http::extract::find_read_access,
    persistence::unix_now,
    state::AppState,
    use_cases::github::{self, job_logs::GitHubJobLogRead},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use scope_domain::{
    github::connection::GitHubConnection,
    github::workflow_jobs::{GitHubJobLogState, github_opening_job, github_run_visible},
};
use scope_postgres::db::GitHubWorkflowRunDetailRead;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct GitHubWorkflowRunQuery {
    held_log_job_id: Option<u64>,
}

pub(crate) async fn get_github_workflow_run(
    State(state): State<AppState>,
    Path((owner, repo, run_id)): Path<(String, String, u64)>,
    Query(query): Query<GitHubWorkflowRunQuery>,
    viewer: Viewer,
) -> Result<Json<GitHubWorkflowRunDetailResponse>, ApiError> {
    let OpenedRun { connection, detail } = open_run(&state, &viewer, &owner, &repo, run_id).await?;
    let now = unix_now()?;
    let jobs = github::workflow_jobs::run_jobs(&state, &connection, &detail, now).await?;
    if connection.is_connected() {
        github::job_logs::queue_readable_logs(&state, &jobs.jobs, now).await?;
    }
    let opening_job = github_opening_job(&detail.read.run, &jobs.jobs);
    let opening_job_log = match opening_job.filter(|job| job.is_completed()) {
        Some(job)
            if query.held_log_job_id == Some(job.github_job_id)
                && state
                    .metadata
                    .repositories()
                    .github_workflow_job_log_kept(job.github_job_id)
                    .await? =>
        {
            None
        }
        Some(job) => github::job_logs::stored_job_log(&state, job)
            .await?
            .map(job_log_response),
        None => None,
    };
    Ok(Json(GitHubWorkflowRunDetailResponse {
        opening_job_id: opening_job.map(|job| job.github_job_id),
        opening_job_log,
        run: github_workflow_run_response(detail.read),
        jobs: jobs
            .jobs
            .into_iter()
            .map(github_workflow_job_response)
            .collect(),
        jobs_not_read_yet: jobs.not_read_yet,
    }))
}

pub(crate) async fn get_github_workflow_job_log(
    State(state): State<AppState>,
    Path((owner, repo, run_id, job_id)): Path<(String, String, u64, u64)>,
    viewer: Viewer,
) -> Result<Json<GitHubWorkflowJobLogResponse>, ApiError> {
    let OpenedRun { connection, .. } = open_run(&state, &viewer, &owner, &repo, run_id).await?;
    let job = state
        .metadata
        .repositories()
        .github_workflow_job(
            &connection.repository_id,
            connection.github_repository_id,
            run_id,
            job_id,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("job not found"))?;
    let log =
        github::job_logs::job_log(&state, &connection, &job, viewer.user_id(), unix_now()?).await?;
    Ok(Json(job_log_response(log)))
}

fn job_log_response(log: GitHubJobLogRead) -> GitHubWorkflowJobLogResponse {
    match log {
        GitHubJobLogRead::NotRun => GitHubWorkflowJobLogResponse::NotRun,
        GitHubJobLogRead::Pending => GitHubWorkflowJobLogResponse::Pending,
        GitHubJobLogRead::Read {
            log: GitHubJobLogState::Expired,
            ..
        } => GitHubWorkflowJobLogResponse::Expired,
        GitHubJobLogRead::Read {
            log: GitHubJobLogState::Kept(log),
            fetched,
        } => GitHubWorkflowJobLogResponse::Kept {
            text: log.text,
            truncated: log.truncated,
            fetched,
        },
    }
}

pub(crate) struct OpenedRun {
    pub(crate) connection: GitHubConnection,
    pub(crate) detail: GitHubWorkflowRunDetailRead,
}

pub(crate) async fn open_run(
    state: &AppState,
    viewer: &Viewer,
    owner: &str,
    repo: &str,
    run_id: u64,
) -> Result<OpenedRun, ApiError> {
    let repo = find_read_access(state, owner, repo, viewer.user_id()).await?;
    let not_found = || ApiError::not_found("workflow run not found");
    if state.github.is_none() {
        return Err(not_found());
    }
    let repositories = state.metadata.repositories();
    let connection = repositories
        .github_connection(&repo.record.id)
        .await?
        .ok_or_else(not_found)?;
    let detail = repositories
        .github_workflow_run(&repo.record.id, connection.github_repository_id, run_id)
        .await?
        .ok_or_else(not_found)?;
    let request_visible = match detail.read.request_id.as_deref() {
        Some(request_id) if !repo.reads_full_view() => {
            match visible_request_change(state, &repo, viewer.user_id(), request_id).await {
                Ok(_) => true,
                Err(error) if error.status() == StatusCode::NOT_FOUND => false,
                Err(error) => return Err(error),
            }
        }
        _ => false,
    };
    if !github_run_visible(
        &repo.access,
        &repo.views,
        connection.visibility,
        request_visible,
    ) {
        return Err(not_found());
    }
    Ok(OpenedRun { connection, detail })
}
