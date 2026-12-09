use super::super::merge_commits::{commit_blocked_behind_held_lock, taken_while_committing};
use super::*;
use std::time::Duration;

const PREPARATION_ON_UNCOMMITTED_BASE: Duration = Duration::from_secs(2);

pub(super) fn merge(
    state: &AppState,
    request_id: &str,
) -> impl std::future::Future<Output = Response> + 'static {
    let app = router(state.clone());
    let route = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}/merge");
    async move { api_request(app, "POST", &route, Some(&bearer_header()), None).await }
}

pub(super) async fn start_owner_request(
    state: &AppState,
    source: &FsPath,
    name: &str,
    files: &[(&str, &str)],
) -> String {
    let started = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests"),
        Some(&bearer_header()),
        Some(&serde_json::json!({ "name": name, "view": "private" }).to_string()),
    )
    .await;
    let request_id = expect_json(started, StatusCode::OK).await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (origin, _server) = spawn_test_server(state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(source, &remote, &bearer_header());
    run_git(
        Some(source),
        &["fetch", &remote, DEFAULT_GIT_BRANCH],
        "fetch main",
    )
    .unwrap();
    run_git(
        Some(source),
        &["checkout", "--detach", "FETCH_HEAD"],
        "pick base",
    )
    .unwrap();
    for (path, content) in files {
        let path = source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run_git(Some(source), &["add", "-A"], "stage owner change").unwrap();
    commit_all(source, &format!("owner change {name}"));
    run_git(
        Some(source),
        &["push", &remote, &format!("HEAD:refs/heads/{name}")],
        "push owner request",
    )
    .unwrap();
    submit_request(router(state.clone()), &request_id, &bearer_header()).await;
    request_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_merge_prepared_on_an_uncommitted_owner_merge_lands_after_it() {
    let (state, _head, source) = git_views_fixture("pipelined-view-merge").await;
    let owner_request = start_owner_request(
        &state,
        &source,
        "owner-fix",
        &[("secret.md", "owner fix\n")],
    )
    .await;
    let agent_request = start_agent_request(&state, "agent-fix").await;
    let checkout = agent_checkout(&state, "pipelined-view-merge-clone").await;
    checkout.commit(
        &[("src/lib.rs", "pub fn lib() -> u8 { 4 }\n")],
        "agent change",
    );
    let pushed = checkout.push("refs/heads/agent-fix", &[]);
    assert!(
        pushed.status.success(),
        "{}",
        String::from_utf8_lossy(&pushed.stderr)
    );
    submit_request(router(state.clone()), &agent_request, &member_bearer()).await;
    let admin = state.metadata.admin();
    let held = admin
        .hold_repository_main_for_tests(TEST_REPO_ID)
        .await
        .unwrap();

    let owner = commit_blocked_behind_held_lock(
        admin.wait_for_aggregate_lock_waiter_for_tests(&held),
        merge(&state, &owner_request),
    )
    .await;
    let agent = taken_while_committing(&state, vec![merge(&state, &agent_request)])
        .await
        .pop()
        .unwrap();
    tokio::time::sleep(PREPARATION_ON_UNCOMMITTED_BASE).await;
    held.rollback().await.unwrap();

    for merged in [owner.await.unwrap(), agent.await.unwrap()] {
        assert_eq!(
            expect_json(merged, StatusCode::OK).await["request"]["state"],
            "Merged"
        );
    }
    assert_eq!(
        live_file_content(&state, "/secret.md").await.as_deref(),
        Some("owner fix\n")
    );
    assert_eq!(
        live_file_content(&state, "/src/lib.rs").await.as_deref(),
        Some("pub fn lib() -> u8 { 4 }\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_owner_and_agent_request_merges_both_land_natively() {
    let repo = ViewRepo::agent().await;
    let owner = bearer_header();
    let member = member_bearer();
    let owner_request = repo
        .native
        .start_request_id(&owner, "owner-fix", "private")
        .await;
    repo.native
        .revise_files(
            ("private", &owner),
            &owner_request,
            &[("/secret.md", b"owner fix\n")],
        )
        .await;
    repo.native.submit(&owner, &owner_request).await;
    let agent_request = start_agent_request(repo.state(), "agent-fix").await;
    repo.native
        .revise_files(
            ("agent", &member),
            &agent_request,
            &[("/src/lib.rs", b"pub fn lib() -> u8 { 4 }\n")],
        )
        .await;
    repo.native.submit(&member, &agent_request).await;

    let (owner_merged, agent_merged) = tokio::join!(
        repo.native.merge_request(&owner_request),
        repo.native.merge_request(&agent_request),
    );
    for (status, merged) in [owner_merged, agent_merged] {
        assert_eq!(status, StatusCode::OK, "{merged}");
        assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    }
    repo.clone_ok("private", Some(&owner), "full").await;
    assert_eq!(
        repo.read("full", "secret.md").as_deref(),
        Some("owner fix\n")
    );
    assert_eq!(
        repo.read("full", "src/lib.rs").as_deref(),
        Some("pub fn lib() -> u8 { 4 }\n")
    );
    repo.clone_ok("agent", Some(&member), "agent").await;
    assert_eq!(repo.read("agent", "secret.md"), None);
    assert_eq!(
        repo.read("agent", "src/lib.rs").as_deref(),
        Some("pub fn lib() -> u8 { 4 }\n")
    );
}
