use super::*;

#[tokio::test]
async fn history_resolves_handles_in_pages_and_details_without_changing_stored_authors() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md"]).await;
    seed_pushes(&state, 1..=2).await;
    let source_id = change_id("push 2");
    assert_ne!(test_owner_id(), TEST_REPO_OWNER);

    for view in ["public", "private"] {
        let owner = view == "private";
        let page = read(&state, &format!("{HISTORY}?feed=all&view={view}"), owner).await;
        assert_eq!(source_ids(&page), push_ids((1..=2).rev()));
        for entry in page["entries"].as_array().unwrap() {
            assert_eq!(entry["author"], TEST_REPO_OWNER);
        }
        let detail = read(&state, &format!("{HISTORY}/{source_id}?view={view}"), owner).await;
        assert_eq!(detail["author"], TEST_REPO_OWNER);
    }

    let zones = [
        ZoneId::parse("public").unwrap(),
        ZoneId::parse("private").unwrap(),
    ];
    for message in ["push 1", "push 2"] {
        let stored = state
            .metadata
            .native_vcs()
            .change(TEST_REPO_ID, &zones, &seed_change_id(message))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.author_id, test_owner_id());
    }
}

#[tokio::test]
async fn public_history_keeps_partial_update_authors_hidden() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md"]).await;
    let files = [("/README.md", "public"), ("/secret.txt", "secret")];
    seed_main(&state, "Private metadata", &files).await;
    let source_id = change_id("Private metadata");

    let page = read(&state, &format!("{HISTORY}?view=public"), false).await;
    assert_eq!(source_ids(&page), [source_id.as_str()]);
    let entry = &page["entries"][0];
    assert!(entry["author"].is_null());
    assert!(entry["occurred_at_unix"].is_null());
    assert_eq!(entry["message"], PROJECTED);
    assert_eq!(entry["file_change_count"], 1);
    let detail = read(&state, &format!("{HISTORY}/{source_id}?view=public"), false).await;
    assert!(detail["author"].is_null());
    assert_eq!(detail["message"], PROJECTED);
    assert_eq!(changed_files(&detail), [("/README.md", "Added", "public")]);
    for leaked in ["Private metadata", "secret", test_owner_id().as_str()] {
        assert!(!page.to_string().contains(leaked), "{leaked}: {page}");
        assert!(!detail.to_string().contains(leaked), "{leaked}: {detail}");
    }

    let owner = read(&state, &format!("{HISTORY}/{source_id}?view=private"), true).await;
    assert_eq!(owner["author"], TEST_REPO_OWNER);
    assert_eq!(owner["message"], "Private metadata");
    assert_eq!(owner["file_change_count"], 2);
}
