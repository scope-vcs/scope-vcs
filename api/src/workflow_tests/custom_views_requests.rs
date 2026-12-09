use super::custom_views::{ViewRepo, member_bearer, text};
use super::*;

mod privacy;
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
