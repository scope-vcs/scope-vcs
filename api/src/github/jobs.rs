use super::GitHubApp;
use super::client::{first_attempt, outcome, parse_time, unavailable, unreadable};
use crate::error::ApiError;
use reqwest::{
    Method, StatusCode,
    header::{CONTENT_RANGE, RANGE},
};
use scope_domain::github::workflow_jobs::{
    GITHUB_JOB_LOG_LIMIT_BYTES, GitHubJobLog, GitHubJobLogState, GitHubWorkflowJob,
    GitHubWorkflowStep,
};
use serde::Deserialize;
use std::time::Duration;

const LOG_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
struct JobsPage {
    jobs: Vec<Job>,
}

#[derive(Deserialize)]
struct Job {
    id: u64,
    run_id: u64,
    #[serde(default = "first_attempt")]
    run_attempt: u32,
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    number: u32,
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
}

impl Job {
    fn into_domain(self) -> Option<GitHubWorkflowJob> {
        let Some((status, conclusion)) = outcome(Some(&self.status), self.conclusion.as_deref())
        else {
            return unreadable(
                "job",
                self.id,
                Some(&self.status),
                self.conclusion.as_deref(),
            );
        };
        let steps = self
            .steps
            .into_iter()
            .filter_map(|step| {
                let (status, conclusion) = outcome(Some(&step.status), step.conclusion.as_deref())?;
                Some(GitHubWorkflowStep {
                    number: step.number,
                    name: step.name,
                    status,
                    conclusion,
                    started_at_unix: step.started_at.as_deref().and_then(parse_time),
                    completed_at_unix: step.completed_at.as_deref().and_then(parse_time),
                })
            })
            .collect();
        Some(GitHubWorkflowJob {
            github_job_id: self.id,
            github_run_id: self.run_id,
            run_attempt: self.run_attempt.max(1),
            name: Some(self.name)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Job".to_string()),
            status,
            conclusion,
            started_at_unix: self.started_at.as_deref().and_then(parse_time),
            completed_at_unix: self.completed_at.as_deref().and_then(parse_time),
            html_url: self.html_url.unwrap_or_default(),
            steps,
        })
    }
}

impl GitHubApp {
    pub(crate) async fn run_attempt_jobs(
        &self,
        installation_id: u64,
        full_name: &str,
        run_id: u64,
        run_attempt: u32,
    ) -> Result<Option<Vec<GitHubWorkflowJob>>, ApiError> {
        Ok(self
            .installation_pages::<JobsPage, _>(
                installation_id,
                &format!("/repos/{full_name}/actions/runs/{run_id}/attempts/{run_attempt}/jobs"),
                "/repos/{owner}/{repo}/actions/runs/{run_id}/attempts/{run_attempt}/jobs",
                |page| page.jobs,
            )
            .await?
            .map(|jobs| jobs.into_iter().filter_map(Job::into_domain).collect()))
    }

    pub(crate) async fn workflow_job(
        &self,
        installation_id: u64,
        full_name: &str,
        job_id: u64,
    ) -> Result<Option<GitHubWorkflowJob>, ApiError> {
        Ok(self
            .installation_get::<Job>(
                installation_id,
                &format!("/repos/{full_name}/actions/jobs/{job_id}"),
                "/repos/{owner}/{repo}/actions/jobs/{job_id}",
            )
            .await?
            .and_then(Job::into_domain))
    }

    pub(crate) async fn job_log(
        &self,
        installation_id: u64,
        full_name: &str,
        job_id: u64,
    ) -> Result<Option<GitHubJobLogState>, ApiError> {
        let Some(token) = self.installation_token(installation_id).await? else {
            return Err(unavailable(format!(
                "GitHub installation {installation_id} no longer exists"
            )));
        };
        let probe = scope_service_runtime::outbound_http::send_traced(
            self.request(
                Method::GET,
                &format!("/repos/{full_name}/actions/jobs/{job_id}/logs"),
            )
            .bearer_auth(token)
            .header(RANGE, "bytes=0-0")
            .timeout(LOG_DOWNLOAD_TIMEOUT),
            "/repos/{owner}/{repo}/actions/jobs/{job_id}/logs",
        )
        .await
        .map_err(|error| unavailable(format!("GitHub was unreachable: {}", error.without_url())))?;
        match probe.status() {
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::GONE => return Ok(Some(GitHubJobLogState::Expired)),
            StatusCode::RANGE_NOT_SATISFIABLE => {
                return Ok(Some(GitHubJobLogState::Kept(GitHubJobLog::from_tail(
                    b"", false,
                ))));
            }
            status if !status.is_success() => {
                return Err(unavailable(format!(
                    "GitHub answered {status} for job {job_id}'s log"
                )));
            }
            _ => {}
        }
        let (mut response, mut dropped) = match ranged_length(&probe)? {
            None => (probe, false),
            Some(length) => {
                let start = length.saturating_sub(GITHUB_JOB_LOG_LIMIT_BYTES as u64);
                let tail = scope_service_runtime::outbound_http::send_traced(
                    self.http
                        .get(probe.url().clone())
                        .header(RANGE, format!("bytes={start}-"))
                        .timeout(LOG_DOWNLOAD_TIMEOUT),
                    "GitHub job log tail",
                )
                .await
                .map_err(|error| {
                    unavailable(format!(
                        "GitHub's log tail was unreachable: {}",
                        error.without_url()
                    ))
                })?;
                let status = tail.status();
                if !status.is_success() {
                    return Err(unavailable(format!(
                        "GitHub answered {status} for the end of job {job_id}'s log"
                    )));
                }
                (tail, start > 0 && status == StatusCode::PARTIAL_CONTENT)
            }
        };
        let mut tail = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            unavailable(format!(
                "GitHub's log download failed: {}",
                error.without_url()
            ))
        })? {
            tail.extend_from_slice(&chunk);
            if tail.len() > 2 * GITHUB_JOB_LOG_LIMIT_BYTES {
                tail.drain(..tail.len() - GITHUB_JOB_LOG_LIMIT_BYTES);
                dropped = true;
            }
        }
        Ok(Some(GitHubJobLogState::Kept(GitHubJobLog::from_tail(
            &tail, dropped,
        ))))
    }
}

fn ranged_length(response: &reqwest::Response) -> Result<Option<u64>, ApiError> {
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Ok(None);
    }
    response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|range| range.to_str().ok())
        .and_then(|range| range.rsplit_once('/'))
        .and_then(|(_, length)| length.parse().ok())
        .map(Some)
        .ok_or_else(|| unavailable("GitHub answered part of a log without its length".to_string()))
}
