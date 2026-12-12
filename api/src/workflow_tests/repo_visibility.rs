use super::*;

async fn set_private(state: &AppState, public_path: Option<&str>) {
    set_test_default_zone(state, "private").await;
    if let Some(path) = public_path {
        set_test_file_zones(state, &[(path, "public")]).await;
    }
}

#[tokio::test]
async fn canonical_rules_alone_do_not_publish_a_repository() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_private(&state, None).await;
    seed_main(&state, "initial", &[("/secret.txt", "secret")]).await;
    let rules = scope_vcs::blob_id(b"");
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "INSERT INTO scope_vcs_path_versions
                 (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
             VALUES ('{TEST_REPO_ID}', 'public', '/.scope/RULES.md', 1, 0, '{rules}', 0, FALSE, TRUE)"
        ))
        .await
        .unwrap();
    let owner = state
        .get(
            "/v1/repos/owner/repo/files/content?path=secret.txt",
            &bearer_header(),
        )
        .ok()
        .await;
    assert_text_content(&owner["content"], "secret");
    state
        .get("/v1/repos/owner/repo/files", None)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    state
        .get("/v1/repos/owner/repo/files/content?path=secret.txt", None)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn logged_in_non_member_cannot_read_repo_without_public_project_files() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let auth = bearer_header_for("user_other", "other@example.com");
    state
        .get("/v1/repos/owner/repo", &auth)
        .expect_status(StatusCode::NOT_FOUND)
        .await;

    state
        .get("/v1/repos/owner/repo/files", &auth)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
}
