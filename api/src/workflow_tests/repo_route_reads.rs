use super::*;
use scope_domain::views::ZoneId;

async fn state_with_docs() -> AppState {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let files = [("/README.md", "hello"), ("/docs.txt", "docs")];
    seed_main(&state, "initial", &files).await;
    state
}

async fn git_state_with_docs() -> AppState {
    let state = git_test_state_with_repo();
    cache_test_jwks(&state);
    let mut repo = git_repo_with_readme(&state);
    let path = ScopePath::parse("/docs.txt").unwrap();
    let content = source_blob(&state, "docs");
    repo.graph.commits[0].changes.push(FileChange {
        label: ZoneId::parse("public").unwrap(),
        path: path.clone(),
        old_content: None,
        new_content: Some(content.clone()),
    });
    repo.live_files.insert(path, content);
    replace_test_repo(&state, repo).await;
    state
}

async fn get(app: &axum::Router, uri: &str, authorization: Option<&str>) -> Response {
    api_request(app.clone(), "GET", uri, authorization, None).await
}

async fn hide_tables(state: &AppState, tables: &[&str]) {
    for table in tables {
        state
            .metadata
            .admin()
            .execute_for_tests(&format!(
                "ALTER TABLE {table} RENAME TO unavailable_{table}"
            ))
            .await
            .unwrap();
    }
}

async fn restore_tables(state: &AppState, tables: &[&str]) {
    for table in tables {
        state
            .metadata
            .admin()
            .execute_for_tests(&format!(
                "ALTER TABLE unavailable_{table} RENAME TO {table}"
            ))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn file_content_and_config_routes_read_no_commit_history() {
    let state = state_with_docs().await;
    let app = router(state.clone());
    let owner = bearer_header();
    let outsider = bearer_header_for("user_outsider", "outsider@example.com");
    let content = "/v1/repos/owner/repo/files/content?path=docs.txt";
    assert_eq!(
        get(&app, content, Some(&owner)).await.status(),
        StatusCode::OK
    );

    let history = [
        "scope_logical_commits",
        "scope_file_changes",
        "scope_visibility_change_sets",
        "scope_visibility_changes",
        "scope_vcs_delta_log",
    ];
    hide_tables(&state, &history).await;
    let file = get(&app, content, Some(&owner)).await;
    let config = get(&app, "/v1/repos/owner/repo/config", Some(&outsider)).await;
    restore_tables(&state, &history).await;

    assert_eq!(file.status(), StatusCode::OK);
    assert_eq!(response_json(file).await["content"]["text"], "docs");
    assert_eq!(config.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn projection_preview_reads_no_repository_invites() {
    let state = git_state_with_docs().await;
    let app = router(state.clone());
    let preview = "/v1/repos/owner/repo/projection-preview?view=public";
    assert_eq!(get(&app, preview, None).await.status(), StatusCode::OK);

    let invites = ["scope_repository_invites"];
    hide_tables(&state, &invites).await;
    let public = get(&app, preview, None).await;
    let private = get(
        &app,
        "/v1/repos/owner/repo/projection-preview?view=private",
        None,
    )
    .await;
    restore_tables(&state, &invites).await;

    assert_eq!(public.status(), StatusCode::OK);
    let public = response_json(public).await;
    let paths = public["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["/README.md", "/docs.txt"]);
    assert_eq!(private.status(), StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_backed_file_content_reads_no_commit_history() {
    let (state, source, _server, _) = super::git_http::first_push_fixture(
        "git-backed-file-content",
        "hello\n",
        Some(("script.sh", "#!/bin/sh\necho hi\n")),
        None,
    )
    .await;
    run_git(
        Some(&source),
        &["push", "-u", "scope", "HEAD:main"],
        "push git-backed files",
    )
    .unwrap();
    let stored = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    assert!(matches!(
        stored.live_files[&ScopePath::parse("/script.sh").unwrap()].content_ref,
        scope_domain::content_ref::ContentRef::GitBlob { .. }
    ));
    let app = router(state.clone());
    let owner = bearer_header();
    let content = "/v1/repos/owner/repo/files/content?path=script.sh";
    cache_test_jwks(&state);
    assert_eq!(
        get(&app, content, Some(&owner)).await.status(),
        StatusCode::OK
    );

    let history = [
        "scope_logical_commits",
        "scope_file_changes",
        "scope_visibility_change_sets",
        "scope_visibility_changes",
    ];
    hide_tables(&state, &history).await;
    let file = get(&app, content, Some(&owner)).await;
    restore_tables(&state, &history).await;

    assert_eq!(file.status(), StatusCode::OK);
    assert_eq!(
        response_json(file).await["content"]["text"],
        "#!/bin/sh\necho hi\n"
    );
}
