use crate::db::github::workflow_runs::{
    GitHubWorkflowRunReference, github_workflow_runs_for_check_suites,
};
use crate::db::requests::tests::{postgres_store, start_public_request};
use scope_domain::requests::{GitHubCheckConclusion, GitHubCheckStatus};
use scope_domain::{
    github::workflow_jobs::{GitHubJobsRead, GitHubWorkflowJob},
    github::workflow_runs::GitHubWorkflowRun,
};

const REPO: &str = "owner/repo";

fn run(branch: &str) -> GitHubWorkflowRun {
    GitHubWorkflowRun {
        github_run_id: 9,
        workflow_name: "ci".into(),
        head_branch: Some(branch.into()),
        head_oid: "a".repeat(40),
        event: "push".into(),
        status: GitHubCheckStatus::InProgress,
        conclusion: None,
        html_url: "https://github.com/octo/repo/actions/runs/9".into(),
        check_suite_id: Some(77),
        run_started_at_unix: Some(10),
        run_attempt: 2,
        updated_at_unix: 10,
    }
}

#[tokio::test]
async fn one_reader_claims_each_jobs_read_and_a_run_names_its_request_and_check_suite() {
    let store = postgres_store();
    start_public_request(&store).await;
    let repositories = store.repositories();
    repositories
        .save_github_workflow_run(REPO, 42, &run("scope/requests/req_1"), 100)
        .await
        .unwrap();

    let detail = repositories
        .github_workflow_run(REPO, 42, 9)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.read.request_id.as_deref(), Some("req_1"));
    assert_eq!(detail.jobs_read, None);
    assert_eq!(
        repositories.github_workflow_run(REPO, 43, 9).await.unwrap(),
        None
    );

    let first = GitHubJobsRead {
        run_attempt: 2,
        read_at_unix: 100,
    };
    assert!(
        repositories
            .replace_github_jobs_read(REPO, 9, None, Some(first))
            .await
            .unwrap()
    );
    let second = GitHubJobsRead {
        run_attempt: 2,
        read_at_unix: 101,
    };
    assert!(
        !repositories
            .replace_github_jobs_read(REPO, 9, None, Some(second))
            .await
            .unwrap()
    );
    assert!(
        repositories
            .replace_github_jobs_read(REPO, 9, Some(first), Some(second))
            .await
            .unwrap()
    );
    assert_eq!(
        repositories
            .github_workflow_run(REPO, 42, 9)
            .await
            .unwrap()
            .unwrap()
            .jobs_read,
        Some(second)
    );
    assert!(
        repositories
            .replace_github_jobs_read(REPO, 9, Some(second), None)
            .await
            .unwrap()
    );
    assert_eq!(
        repositories
            .github_workflow_run(REPO, 42, 9)
            .await
            .unwrap()
            .unwrap()
            .jobs_read,
        None
    );

    assert_eq!(
        github_workflow_runs_for_check_suites(repositories.db.as_ref(), REPO, 42, &[77, 78])
            .await
            .unwrap(),
        [(
            77,
            GitHubWorkflowRunReference {
                github_run_id: 9,
                workflow_name: "ci".into()
            }
        )]
    );
    assert!(
        github_workflow_runs_for_check_suites(repositories.db.as_ref(), REPO, 43, &[77])
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_stale_reader_cannot_finish_a_recreated_jobs_read() {
    let store = postgres_store();
    let repositories = store.repositories();
    repositories
        .queue_github_workflow_job_read(REPO, 42, 9, 100)
        .await
        .unwrap();
    let stale = repositories
        .claim_due_github_workflow_job_reads(100, 200, 10)
        .await
        .unwrap()
        .remove(0);
    let finished = repositories
        .claim_due_github_workflow_job_reads(200, 300, 10)
        .await
        .unwrap()
        .remove(0);
    repositories
        .finish_github_workflow_job_read(&finished, None, 200)
        .await
        .unwrap();
    repositories
        .queue_github_workflow_job_read(REPO, 42, 9, 201)
        .await
        .unwrap();
    let current = repositories
        .claim_due_github_workflow_job_reads(201, 301, 10)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(
        (stale.attempts, stale.generation),
        (current.attempts, current.generation)
    );
    assert_ne!(stale.read_id, current.read_id);
    repositories
        .finish_github_workflow_job_read(&stale, None, 201)
        .await
        .unwrap();
    repositories
        .finish_github_workflow_job_read(&current, Some(230), 201)
        .await
        .unwrap();
    assert_eq!(
        repositories
            .claim_due_github_workflow_job_reads(230, 330, 10)
            .await
            .unwrap()
            .remove(0)
            .read_id,
        current.read_id
    );
}

#[tokio::test]
async fn an_opened_log_is_read_next_unless_it_is_being_read_or_waiting_to_retry() {
    const NOW: u64 = 1_800_000_000;
    let store = postgres_store();
    start_public_request(&store).await;
    let repositories = store.repositories();
    repositories
        .save_github_workflow_run(REPO, 42, &run("main"), NOW)
        .await
        .unwrap();
    let jobs = [1, 2, 3, 4].map(|github_job_id| GitHubWorkflowJob {
        github_job_id,
        github_run_id: 9,
        run_attempt: 2,
        name: format!("job {github_job_id}"),
        status: GitHubCheckStatus::Completed,
        conclusion: Some(GitHubCheckConclusion::Success),
        started_at_unix: Some(NOW),
        completed_at_unix: Some(NOW),
        html_url: String::new(),
        steps: Vec::new(),
    });
    repositories
        .save_github_workflow_jobs(REPO, 42, &jobs, NOW)
        .await
        .unwrap();
    let claim = async |now_unix: u64| {
        let claimed = repositories
            .claim_due_github_job_log_reads(now_unix, now_unix + 300, 1)
            .await
            .unwrap();
        claimed.into_iter().next()
    };
    let open = async |github_job_id: u64, now_unix: u64| {
        repositories
            .move_github_job_log_read_ahead(github_job_id, now_unix)
            .await
            .unwrap();
    };

    repositories
        .queue_github_job_log_reads(&[1], NOW)
        .await
        .unwrap();
    repositories
        .queue_github_job_log_reads(&[2, 3, 4], NOW + 2)
        .await
        .unwrap();
    open(4, NOW + 2).await;
    open(3, NOW + 3).await;
    open(4, NOW + 4).await;
    let opened_first = claim(NOW + 4).await.unwrap();
    assert_eq!(opened_first.github_job_id, 4);

    open(4, NOW + 5).await;
    assert_eq!(claim(NOW + 5).await.unwrap().github_job_id, 3);
    repositories
        .finish_github_job_log_read(&opened_first, Some(NOW + 36))
        .await
        .unwrap();
    open(4, NOW + 6).await;
    open(2, NOW + 3_601).await;
    let waited_an_hour = claim(NOW + 6).await.unwrap();
    assert_eq!(waited_an_hour.github_job_id, 1);
    assert_eq!(claim(NOW + 6).await.unwrap().github_job_id, 2);
    assert_eq!(claim(NOW + 6).await, None);
}
