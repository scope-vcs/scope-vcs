use super::super::native_vcs::{MEMBER_SUBJECT, member, owner};
use super::*;
use crate::runtime_budgets::RuntimeBudgets;
use scope_domain::github::workflow_jobs::{GitHubJobLog, GitHubJobLogState, GitHubWorkflowJob};

#[tokio::test]
async fn a_history_search_reads_past_jobs_without_logs_and_says_when_more_remain() {
    let (native, _fake) = github_checks::connected_native(&[]).await;
    let mut state = native.state.clone();
    let resource = public_mcp_resource().unwrap();
    for (agent, subject) in [
        (OWNER_AGENT, TEST_CLERK_USER_ID),
        (OUTSIDER_AGENT, MEMBER_SUBJECT),
    ] {
        grant(&state, agent, subject, &["read"], &resource);
    }
    for session in [owner(), member()] {
        native
            .app
            .get(format!("/v1/repos/{TEST_REPO_ID}"), &session)
            .expect_status(StatusCode::OK)
            .await;
    }
    let kept = |text: &str| {
        GitHubJobLogState::Kept(GitHubJobLog {
            text: text.into(),
            truncated: false,
        })
    };
    github_checks::failed_run(&state, TEST_REPO_ID, 1, kept("rare failure")).await;
    github_checks::failed_run(&state, TEST_REPO_ID, 2, kept("something else")).await;
    let repositories = state.metadata.repositories();
    let github = fake_github::GITHUB_REPOSITORY_ID;
    let job = repositories
        .github_workflow_job(TEST_REPO_ID, github, 2, 20)
        .await
        .unwrap()
        .unwrap();
    let without_logs = (1_000..1_400)
        .map(|github_job_id| GitHubWorkflowJob {
            github_job_id,
            ..job.clone()
        })
        .collect::<Vec<_>>();
    repositories
        .save_github_workflow_jobs(TEST_REPO_ID, github, &without_logs, unix_now())
        .await
        .unwrap();
    let search = async |state: &AppState, agent: &str, cursor: &Value| {
        let args = json!({"repo": TEST_REPO_ID, "query": "rare failure", "cursor": cursor});
        let call = legacy_call("ci_log_search", args);
        let response = rpc(&router(state.clone()), Some(agent), call).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };

    let refused = search(&state, OUTSIDER_AGENT, &Value::Null).await;
    assert_eq!(refused["isError"], true);
    assert!(!refused.to_string().contains("rare failure"), "{refused}");
    let whole = search(&state, OWNER_AGENT, &Value::Null).await["structuredContent"].clone();
    assert_eq!(whole["matches"][0]["job_id"], 10);
    assert_eq!(whole["logs_searched"], 2);
    assert_eq!(whole["logs_unavailable"], 400);
    assert_eq!(whole["more_to_search"], false);
    assert_eq!(whole["next_cursor"], Value::Null);

    state.runtime_budgets = Arc::new(RuntimeBudgets::without_waiting());
    let mut parts = vec![search(&state, OWNER_AGENT, &Value::Null).await];
    while parts.last().unwrap()["structuredContent"]["more_to_search"] == true {
        assert_eq!(
            parts.last().unwrap()["structuredContent"]["matches"],
            json!([])
        );
        let cursor = &parts.last().unwrap()["structuredContent"]["next_cursor"];
        parts.push(search(&state, OWNER_AGENT, cursor).await);
    }
    assert_eq!(parts.len(), 4);
    assert_eq!(
        parts.last().unwrap()["structuredContent"]["matches"],
        whole["matches"]
    );
    for total in ["logs_searched", "logs_unavailable"] {
        let sum = parts
            .iter()
            .map(|part| part["structuredContent"][total].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(whole[total], sum);
    }

    let budgets = &state.runtime_budgets;
    let own = budgets.admit_log_search(&test_owner_id()).await.ok();
    let mut others = Vec::new();
    while let Ok(turn) = budgets
        .admit_log_search(&format!("person {}", others.len()))
        .await
    {
        others.push(turn);
    }
    assert!(own.is_some() && !others.is_empty());
    drop(others);
    let busy = search(&state, OWNER_AGENT, &Value::Null).await;
    assert_eq!(busy["isError"], true);
    assert_eq!(busy["structuredContent"].get("matches"), None);
    drop(own);
    let retried = search(&state, OWNER_AGENT, &Value::Null).await;
    assert_eq!(retried["isError"], false);
}
