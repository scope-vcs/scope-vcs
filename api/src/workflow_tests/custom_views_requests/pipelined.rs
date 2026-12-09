use super::*;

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
