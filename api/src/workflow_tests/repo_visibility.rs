use super::*;
use serde_json::json;

async fn mutate_repo(state: &AppState, configure: impl FnOnce(&mut Repository)) {
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            configure(repo);
            repo.bump_content_version();
        })
        .await
        .unwrap();
}

async fn set_private(state: &AppState, public_path: Option<&str>) {
    set_test_default_zone(state, "private").await;
    if let Some(path) = public_path {
        set_test_file_zones(state, &[(path, "public")]).await;
    }
}

async fn seed_mixed(state: &AppState) {
    let files = [("/README.md", "hello"), ("/secret.txt", "secret")];
    seed_main(state, "initial", &files).await;
}

#[tokio::test]
async fn public_file_content_uses_visible_domain_state_while_projection_rebuilds() {
    let state = test_state_with_repo();
    set_private(&state, Some("/README.md")).await;
    seed_mixed(&state).await;

    let response = api_request(
        router(state.clone()),
        "GET",
        "/v1/repos/owner/repo/files/content?path=README.md",
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response_json(response).await["content"]["text"], "hello");
    let private = api_request(
        router(state),
        "GET",
        "/v1/repos/owner/repo/files/content?path=secret.txt",
        None,
        None,
    )
    .await;
    assert_eq!(private.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn file_content_hides_unpublished_repo_during_projection_rebuild() {
    let state = test_state_with_repo();
    set_private(&state, None).await;
    seed_main(&state, "private version", &[("/secret.txt", "secret")]).await;
    mutate_repo(&state, |repo| {
        repo.record.lifecycle_state = RepoLifecycleState::AwaitingFirstPush;
    })
    .await;

    let response = api_request(
        router(state),
        "GET",
        "/v1/repos/owner/repo/files/content?path=secret.txt",
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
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

#[tokio::test]
async fn owner_profile_lists_only_repositories_visible_to_the_viewer() {
    let state = test_state_with_repo();

    let anonymous = api_request(
        router(state.clone()),
        "GET",
        "/v1/users/owner/repos",
        None,
        None,
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::OK);
    assert_eq!(response_json(anonymous).await["repositories"], json!([]));

    cache_test_jwks(&state);
    let owner = api_request(
        router(state.clone()),
        "GET",
        "/v1/users/owner/repos",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(owner.status(), StatusCode::OK);
    assert_eq!(
        response_json(owner).await["repositories"][0]["id"],
        TEST_REPO_ID
    );

    seed_mixed(&state).await;

    let anonymous = api_request(
        router(state.clone()),
        "GET",
        "/v1/users/owner/repos",
        None,
        None,
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::OK);
    let profile = response_json(anonymous).await;
    assert_eq!(profile["handle"], "owner");
    assert_eq!(profile["repositories"][0]["id"], TEST_REPO_ID);
    assert!(profile["repositories"][0].get("default_view").is_none());

    let unknown = api_request(router(state), "GET", "/v1/users/missing/repos", None, None).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
}
