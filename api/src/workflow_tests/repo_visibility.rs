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
    let owner = api_request(
        router(state.clone()),
        "GET",
        "/v1/repos/owner/repo/files/content?path=secret.txt",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_text_content(
        &expect_json(owner, StatusCode::OK).await["content"],
        "secret",
    );
    let files = api_request(
        router(state.clone()),
        "GET",
        "/v1/repos/owner/repo/files",
        None,
        None,
    )
    .await;
    assert_eq!(files.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        api_request(
            router(state),
            "GET",
            "/v1/repos/owner/repo/files/content?path=secret.txt",
            None,
            None
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn logged_in_non_member_cannot_read_repo_without_public_project_files() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let auth = bearer_header_for("user_other", "other@example.com");
    let repo = api_request(
        router(state.clone()),
        "GET",
        "/v1/repos/owner/repo",
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(repo.status(), StatusCode::NOT_FOUND);

    let files = api_request(
        router(state),
        "GET",
        "/v1/repos/owner/repo/files",
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(files.status(), StatusCode::NOT_FOUND);
}
