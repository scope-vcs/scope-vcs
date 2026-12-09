use super::super::custom_views::{ViewRepo, assign_member, text, zone};
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_main_push_through_the_agent_view_lands_on_main_through_its_zones() {
    let repo = ViewRepo::agent().await;
    assign_member(repo.state(), "agent", true).await;
    let member = member_bearer();
    let owner = bearer_header();
    repo.clone_ok("agent", Some(&member), "agent").await;
    let agent_main = repo.remote_main("agent", &member).await;
    let public_main = repo.remote_main("public", &owner).await;
    repo.commit(
        "agent",
        &[("src/main.rs", "fn main() { run() }\n")],
        "agent main",
    )
    .await;
    let before = repo.frontier().await;
    let refused = repo
        .push("agent", &member, "private", "HEAD:refs/heads/main")
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
    assert_eq!(repo.frontier().await, before);

    repo.push_ok("agent", &member, "agent", "HEAD:refs/heads/main")
        .await;
    let landed = repo.frontier().await;
    assert_eq!(landed[&zone("agent")], before[&zone("agent")] + 1);
    assert_eq!(
        landed
            .iter()
            .filter(|(zone, seq)| before.get(*zone) != Some(*seq))
            .count(),
        1,
        "{landed:?}"
    );
    assert!(
        repo.state()
            .metadata
            .requests()
            .requests_by_repo_id(TEST_REPO_ID)
            .await
            .unwrap()
            .is_empty()
    );
    let agent_landed = repo.remote_main("agent", &member).await;
    assert_ne!(agent_landed, agent_main);
    let pushed_tree = repo.ok("agent", None, &["rev-parse", "HEAD^{tree}"]).await;
    repo.ok(
        "agent",
        Some(&member),
        &["fetch", "--quiet", &repo.url("agent"), "main"],
    )
    .await;
    assert_eq!(
        repo.ok("agent", None, &["rev-parse", "FETCH_HEAD"]).await,
        agent_landed
    );
    assert_eq!(
        repo.ok("agent", None, &["rev-parse", "FETCH_HEAD^{tree}"])
            .await,
        pushed_tree
    );
    assert_eq!(
        repo.ok("agent", None, &["rev-parse", "FETCH_HEAD^"]).await,
        agent_main
    );
    repo.clone_ok("private", Some(&owner), "full").await;
    assert_eq!(
        repo.read("full", "src/main.rs").as_deref(),
        Some("fn main() { run() }\n")
    );
    assert_eq!(
        repo.read("full", "secret.md").as_deref(),
        Some("owner only\n")
    );
    assert_eq!(repo.remote_main("public", &owner).await, public_main);

    repo.ok(
        "agent",
        None,
        &["reset", "--quiet", "--hard", agent_main.as_str()],
    )
    .await;
    repo.commit(
        "agent",
        &[("src/lib.rs", "pub fn lib() -> u8 { 1 }\n")],
        "stale agent main",
    )
    .await;
    let stale = repo
        .push("agent", &member, "agent", "+HEAD:refs/heads/main")
        .await;
    assert!(!stale.status.success(), "{}", text(&stale));
    assert!(text(&stale).contains("fast-forward"), "{}", text(&stale));
    assert_eq!(repo.frontier().await, landed);

    repo.ok(
        "agent",
        None,
        &["reset", "--quiet", "--hard", agent_landed.as_str()],
    )
    .await;
    repo.commit("agent", &[("ops/deploy.sh", "echo deploy\n")], "touch ops")
        .await;
    let hidden = repo
        .push("agent", &member, "agent", "HEAD:refs/heads/main")
        .await;
    assert!(!hidden.status.success(), "{}", text(&hidden));
    assert!(
        text(&hidden).contains("/ops/deploy.sh"),
        "{}",
        text(&hidden)
    );
    assert_eq!(repo.frontier().await, landed);
}
