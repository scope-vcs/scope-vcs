use super::super::fake_github::{github_json, github_state};
use super::*;
use scope_domain::{
    github::workflow_jobs::{GitHubJobLog, GitHubJobLogState, GitHubJobsRead, GitHubWorkflowJob},
    github::workflow_runs::GitHubWorkflowRun,
    requests::{GitHubCheckConclusion, GitHubCheckStatus},
};

const KEPT_RUN: u64 = 1;
const EXPIRED_RUN: u64 = 2;

pub(in crate::workflow_tests) async fn failed_run(
    state: &AppState,
    repo_id: &str,
    run_id: u64,
    log: GitHubJobLogState,
) -> u64 {
    let repositories = state.metadata.repositories();
    let (now, job_id) = (unix_now(), run_id * 10);
    let run = GitHubWorkflowRun {
        github_run_id: run_id,
        workflow_name: "ci".into(),
        head_branch: None,
        head_oid: "a".repeat(40),
        event: "push".into(),
        status: GitHubCheckStatus::InProgress,
        conclusion: None,
        html_url: String::new(),
        check_suite_id: Some(run_id),
        run_started_at_unix: Some(now),
        run_attempt: 1,
        updated_at_unix: now,
    };
    let failed = GitHubWorkflowJob {
        github_job_id: job_id,
        github_run_id: run_id,
        run_attempt: 1,
        name: "test".into(),
        status: GitHubCheckStatus::Completed,
        conclusion: Some(GitHubCheckConclusion::Failure),
        started_at_unix: Some(now),
        completed_at_unix: Some(now),
        html_url: String::new(),
        steps: Vec::new(),
    };
    repositories
        .save_github_workflow_run(repo_id, GITHUB_REPOSITORY_ID, &run, now)
        .await
        .unwrap();
    repositories
        .save_github_workflow_jobs(repo_id, GITHUB_REPOSITORY_ID, &[failed], now)
        .await
        .unwrap();
    repositories
        .save_github_workflow_job_log(job_id, &log, now)
        .await
        .unwrap();
    let read = GitHubJobsRead {
        run_attempt: 1,
        read_at_unix: now,
    };
    repositories
        .replace_github_jobs_read(repo_id, run_id, None, Some(read))
        .await
        .unwrap();
    job_id
}

async fn opening_log(state: &AppState, run_id: u64, held: Option<u64>) -> serde_json::Value {
    let query = held.map_or_else(String::new, |job_id| format!("?held_log_job_id={job_id}"));
    let mut detail = github_json(state, "GET", &format!("/workflow-runs/{run_id}{query}")).await;
    assert_eq!(detail["opening_job_id"], run_id * 10);
    detail["opening_job_log"].take()
}

#[tokio::test]
async fn a_run_page_is_sent_its_failed_log_unless_it_already_holds_that_log() {
    let (state, _fake) = github_state().await;
    connect_test_repository(&state, GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME, 0).await;
    let kept = GitHubJobLogState::Kept(GitHubJobLog {
        text: "assertion failed".into(),
        truncated: false,
    });
    let kept_job = failed_run(&state, TEST_REPO_ID, KEPT_RUN, kept).await;
    let expired_job = failed_run(
        &state,
        TEST_REPO_ID,
        EXPIRED_RUN,
        GitHubJobLogState::Expired,
    )
    .await;

    for held in [None, Some(expired_job)] {
        let log = opening_log(&state, KEPT_RUN, held).await;
        assert_eq!(log["text"], "assertion failed");
    }
    assert!(
        opening_log(&state, KEPT_RUN, Some(kept_job))
            .await
            .is_null()
    );
    let log = opening_log(&state, EXPIRED_RUN, Some(expired_job)).await;
    assert_eq!(log["state"], "expired");
}
