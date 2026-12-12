use super::*;
use scope_domain::requests::{RequestBase, RequestStackStatus};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_agent_view_stack_retargets_to_actual_view_main_and_lands_native_commits_in_order() {
    let repo = ViewRepo::agent().await;
    let member = member_bearer();
    let parent_id = pushed_agent_request(
        &repo,
        "agent-parent",
        &[("src/lib.rs", "pub fn lib() -> u8 { 7 }\n")],
    )
    .await;
    let parent_head = repo.change(&parent_id).await["head_oid"]
        .as_str()
        .unwrap()
        .to_string();
    let parent_revision =
        repo.native.changes(&member, &parent_id, "").await["comparison"]["revision_id"].clone();
    let child_id = repo
        .native
        .start_with(
            &member,
            serde_json::json!({
                "name": "agent-child", "view": "agent", "base": {
                    "kind": "request", "request_id": parent_id,
                    "revision_id": parent_revision, "head_oid": parent_head
                }
            }),
        )
        .await;
    repo.fetch_requests("agent", Some(&member), "agent").await;
    repo.ok(
        "agent",
        None,
        &["checkout", "--quiet", "-b", "child", "scope/agent-parent"],
    )
    .await;
    repo.commit(
        "agent",
        &[("src/child.rs", "pub fn child() -> u8 { 8 }\n")],
        "child agent layer",
    )
    .await;
    repo.push_ok("agent", &member, "agent", "HEAD:refs/requests/agent-child")
        .await;
    repo.native.submit(&member, &child_id).await;
    let child_head = repo.change(&child_id).await["head_oid"].clone();
    let child_revision = repo
        .state()
        .metadata
        .native_vcs()
        .latest_request_revision(&child_id)
        .await
        .unwrap()
        .unwrap()
        .revision_id;
    let before = repo.native.changes(&member, &child_id, "").await;
    assert_eq!(before["comparison"]["base_oid"], parent_head.as_str());
    assert_eq!(
        before["comparison"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["src/child.rs"]
    );
    let (status, refused) = repo.native.merge_request(&child_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (status, merged) = repo.native.merge_request(&parent_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");

    let actual_view_main = repo.remote_main("agent", &member).await;
    let canonical_main = repo.remote_main("private", &bearer_header()).await;
    assert_ne!(actual_view_main, canonical_main);
    let retargeted = repo
        .state()
        .metadata
        .requests()
        .request_by_id(&child_id)
        .await
        .unwrap()
        .unwrap();
    let change = retargeted.change().unwrap();
    assert_eq!(change.head_oid, child_head.as_str().unwrap());
    assert_eq!(
        change.base,
        RequestBase::Main {
            review_base_oid: parent_head.clone()
        }
    );
    assert_eq!(change.main_ancestor_oid, repo.native_main("agent").await);
    assert_ne!(change.main_ancestor_oid, repo.native_main("private").await);
    assert_eq!(change.stack_status, RequestStackStatus::Main);
    assert_eq!(
        repo.state()
            .metadata
            .native_vcs()
            .latest_request_revision(&child_id)
            .await
            .unwrap()
            .unwrap()
            .revision_id,
        child_revision
    );
    let after = repo.native.changes(&member, &child_id, "").await;
    assert_eq!(after["comparison"], before["comparison"]);
    let (status, merged) = repo.native.merge_request(&child_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");

    repo.clone_ok("agent", Some(&member), "landed").await;
    assert_eq!(
        repo.ok(
            "landed",
            None,
            &["rev-list", "--count", &format!("{actual_view_main}^..HEAD")]
        )
        .await,
        "2"
    );
    assert_eq!(
        repo.ok("landed", None, &["rev-parse", "HEAD^"]).await,
        actual_view_main
    );
    for (path, expected) in [
        ("src/lib.rs", "pub fn lib() -> u8 { 7 }\n"),
        ("src/child.rs", "pub fn child() -> u8 { 8 }\n"),
    ] {
        assert_eq!(repo.read("landed", path).as_deref(), Some(expected));
    }
}
