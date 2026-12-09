use super::custom_views::{
    ViewRepo, agent_checkout, agent_state, assign_member, config_with, custom_view,
    git_views_fixture, member_bearer, push_config, stored_repo, text, view,
};
use super::git_request_refs::github_checks::{REQUIRED_CHECK, checks, connect_github, push_pass};
use super::*;

mod incremental;
mod pipelined;
mod privacy;
mod review;
mod stacks;

async fn start_agent_request(state: &AppState, name: &str) -> String {
    let started = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests"),
        Some(&member_bearer()),
        Some(&serde_json::json!({ "name": name, "view": "agent" }).to_string()),
    )
    .await;
    let started = expect_json(started, StatusCode::OK).await;
    assert_eq!(started["request"]["view"], "agent");
    started["request"]["id"].as_str().unwrap().to_string()
}

async fn pushed_agent_request(repo: &ViewRepo, name: &str, files: &[(&str, &str)]) -> String {
    let member = member_bearer();
    let request_id = start_agent_request(repo.state(), name).await;
    repo.clone_ok("agent", Some(&member), "agent").await;
    repo.commit("agent", files, "agent change").await;
    let refspec = format!("HEAD:refs/requests/{name}");
    repo.push_ok("agent", &member, "agent", &refspec).await;
    repo.native.submit(&member, &request_id).await;
    request_id
}

async fn latest_change_files(repo: &ViewRepo, history_view: &str) -> Vec<(String, String)> {
    let owner = bearer_header();
    let page = repo
        .get(
            &format!("/v1/repos/owner/repo/history?view={history_view}"),
            &owner,
        )
        .await;
    let entry = &page["entries"][0];
    let detail = repo
        .get(
            &format!(
                "/v1/repos/owner/repo/history/{}?view={history_view}",
                entry["source_id"].as_str().unwrap()
            ),
            &owner,
        )
        .await;
    let mut files = detail["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["path"].as_str().unwrap().to_string(),
                file["label"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

fn labelled(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, label)| (path.to_string(), label.to_string()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_request_merge_keeps_its_commits_only_in_the_agent_view() {
    let repo = ViewRepo::agent().await;
    let member = member_bearer();
    let owner = bearer_header();
    let agent_main_before = repo.remote_main("agent", &member).await;
    let request_id = pushed_agent_request(
        &repo,
        "agent-fix",
        &[
            ("docs/guide.md", "guide from the agent\n"),
            ("src/lib.rs", "pub fn lib() -> u8 { 4 }\n"),
        ],
    )
    .await;
    let lib_oid = repo
        .ok("agent", None, &["rev-parse", "HEAD:src/lib.rs"])
        .await;
    let pushed_head = repo.ok("agent", None, &["rev-parse", "HEAD"]).await;
    let request_head = repo.change(&request_id).await["head_oid"]
        .as_str()
        .unwrap()
        .to_string();
    let mut events = privacy::merged_event_stream(repo.state()).await;

    let (status, merged) = repo.native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged");
    let full_main = repo.remote_main("private", &owner).await;
    let merged_main = merged["request"]["merged_main_oid"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(full_main, request_head);
    privacy::assert_readable_without_private_oids(
        repo.state(),
        &request_id,
        &request_head,
        &[&full_main, &merged_main],
        "done",
    )
    .await;
    privacy::assert_merged_event(&mut events, &full_main).await;

    assert_eq!(
        latest_change_files(&repo, "agent").await,
        labelled(&[("/docs/guide.md", "public"), ("/src/lib.rs", "agent")])
    );
    assert_eq!(
        latest_change_files(&repo, "private").await,
        labelled(&[("/docs/guide.md", "public"), ("/src/lib.rs", "agent")])
    );
    assert_eq!(
        latest_change_files(&repo, "public").await,
        labelled(&[("/docs/guide.md", "public")])
    );

    repo.clone_ok("agent", Some(&member), "merged").await;
    let agent_main = repo.ok("merged", None, &["rev-parse", "HEAD"]).await;
    assert_ne!(agent_main, agent_main_before);
    assert_eq!(
        repo.ok("merged", None, &["rev-parse", "HEAD^"]).await,
        agent_main_before
    );
    assert_eq!(
        repo.read("merged", "src/lib.rs").as_deref(),
        Some("pub fn lib() -> u8 { 4 }\n")
    );

    repo.clone_ok("public", None, "public").await;
    assert_eq!(repo.files("public").await, ["README.md", "docs/guide.md"]);
    assert_eq!(
        repo.read("public", "docs/guide.md").as_deref(),
        Some("guide from the agent\n")
    );
    for hidden in [&pushed_head, &lib_oid, &agent_main] {
        assert!(!repo.has_object("public", hidden).await, "{hidden}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_request_reaches_github_on_a_canonical_check_commit_only_after_full_view_approval()
{
    let mut state = agent_state().await;
    let fake = connect_github(&mut state, &[REQUIRED_CHECK]).await;
    let repo = ViewRepo::serve(state).await;
    let state = repo.state().clone();
    let member = member_bearer();
    let agent_main = repo.native_main("agent").await;
    let request_id = pushed_agent_request(
        &repo,
        "agent-checked",
        &[("src/lib.rs", "pub fn lib() -> u8 { 5 }\n")],
    )
    .await;
    let change = repo.change(&request_id).await;
    let head = change["head_oid"].as_str().unwrap().to_string();
    assert_eq!(change["base"]["review_base_oid"], agent_main.as_str());
    state.check_refreshes.settled().await;

    let evaluation = state
        .metadata
        .requests()
        .request_check_evaluation(&request_id, &head)
        .await
        .unwrap()
        .unwrap();
    let base = evaluation.check_commit_base.clone().unwrap();
    let canonical_main = state
        .metadata
        .native_vcs()
        .main_state(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap()
        .main_oid;
    assert_eq!(base.canonical_main_oid, canonical_main);
    assert_eq!(base.view_base_oid, agent_main);
    assert_ne!(evaluation.tested_oid, head);

    let branch = format!("scope/requests/{request_id}");
    let waiting = checks(&state, &request_id, &member).await;
    assert_eq!(waiting["state"], "awaiting-approval");
    assert_eq!(waiting["can_approve"], false);
    assert_eq!(push_pass(&state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&branch), None);
    let approve = |bearer: String| {
        let state = state.clone();
        let body = serde_json::json!({ "expected_head_oid": head }).to_string();
        let route =
            scope_api_contract::routes::repo_request_checks_approve("owner", "repo", &request_id);
        async move { api_request(router(state), "POST", &route, Some(&bearer), Some(&body)).await }
    };
    assert_eq!(
        approve(member.clone()).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(push_pass(&state, unix_now()).await, 0);
    assert_eq!(fake.branch_head(&branch), None);
    let owner_view = checks(&state, &request_id, &bearer_header()).await;
    assert_eq!(owner_view["can_approve"], true);
    let approved = expect_json(approve(bearer_header()).await, StatusCode::OK).await;
    assert_eq!(approved["state"], "started");
    let full_main = repo.remote_main("private", &bearer_header()).await;
    privacy::assert_readable_without_private_oids(
        &state,
        &request_id,
        &head,
        &[&canonical_main, &full_main, &evaluation.tested_oid],
        "active",
    )
    .await;

    state.check_refreshes.settled().await;
    assert_eq!(push_pass(&state, unix_now()).await, 1);
    assert_eq!(
        fake.branch_head(&branch),
        Some(evaluation.tested_oid.clone())
    );
    let github = fake.repository_path();
    let show =
        |spec: String| git_stdout_text(&github, &["show", &spec], "read the check commit").unwrap();
    assert_eq!(
        show(format!("{}:secret.md", evaluation.tested_oid)),
        "owner only\n"
    );
    assert_eq!(
        show(format!("{}:src/lib.rs", evaluation.tested_oid)),
        "pub fn lib() -> u8 { 5 }\n"
    );
    let parents = git_stdout_text(
        &github,
        &["show", "-s", "--format=%P", &evaluation.tested_oid],
        "read the check commit parents",
    )
    .unwrap();
    assert!(
        parents.split_whitespace().any(|parent| parent == full_main),
        "{parents}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_request_push_touching_a_path_the_agent_view_never_showed_is_rejected() {
    let repo = ViewRepo::agent().await;
    let member = member_bearer();
    let request_id = start_agent_request(repo.state(), "agent-hidden").await;
    repo.clone_ok("agent", Some(&member), "agent").await;
    repo.commit("agent", &[("ops/deploy.sh", "echo deploy\n")], "touch ops")
        .await;
    let pushed = repo
        .push("agent", &member, "agent", "HEAD:refs/requests/agent-hidden")
        .await;
    assert!(!pushed.status.success(), "{}", text(&pushed));
    assert!(
        text(&pushed).contains("cannot change path /ops/deploy.sh"),
        "{}",
        text(&pushed)
    );
    let request = repo
        .state()
        .metadata
        .requests()
        .request_by_id(&request_id)
        .await
        .unwrap()
        .unwrap();
    assert!(request.change().unwrap().pushed_at_unix.is_none());
    assert!(
        repo.state()
            .metadata
            .native_vcs()
            .latest_request_revision(&request_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_view_cannot_be_removed_while_a_request_is_open_in_it() {
    let (state, head, _source) = git_views_fixture("agent-view-removal-request").await;
    let started = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests"),
            Some(&bearer_header()),
            Some(&serde_json::json!({ "name": "agent-pending", "view": "agent" }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let request_id = started["request"]["id"].as_str().unwrap();
    assign_member(&state, "public", false).await;
    expect_json(
        push_config(
            &state,
            &head,
            &config_with(vec![custom_view("agent", "Agent", &["public"])], &[]),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let without_agent = config_with(Vec::new(), &[]);

    let refused = expect_json(
        push_config(&state, &head, &without_agent).await,
        StatusCode::CONFLICT,
    )
    .await;
    assert!(
        refused
            .to_string()
            .contains("view Agent cannot be removed because requests are still open in it"),
        "{refused}"
    );
    assert!(
        stored_repo(&state)
            .await
            .repo_config
            .views()
            .get(&view("agent"))
            .is_some()
    );

    expect_json(
        api_request(
            router(state.clone()),
            "DELETE",
            &format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}"),
            Some(&bearer_header()),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    expect_json(
        push_config(&state, &head, &without_agent).await,
        StatusCode::OK,
    )
    .await;
    assert!(
        stored_repo(&state)
            .await
            .repo_config
            .views()
            .get(&view("agent"))
            .is_none()
    );
}
