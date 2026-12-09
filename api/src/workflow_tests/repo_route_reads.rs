use super::*;

async fn state_with_docs() -> AppState {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let files = [("/README.md", "hello"), ("/docs.txt", "docs")];
    seed_main(&state, "initial", &files).await;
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
