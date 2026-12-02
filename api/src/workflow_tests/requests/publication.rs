use super::*;
use scope_domain::views::ViewId;

#[tokio::test]
async fn public_request_reads_and_start_use_current_head_before_projection_rebuild() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let source = temp_git_repo("request-publication-read");
    fs::write(source.join("README.md"), "before\n").unwrap();
    fs::create_dir_all(source.join("internal")).unwrap();
    fs::write(source.join("internal/notes.md"), "private\n").unwrap();
    run_git(Some(&source), &["add", "."], "stage publication fixture").unwrap();
    commit_all(&source, "initial public and private content");
    let mut config = repo_config(ViewId::parse("public").unwrap());
    config
        .files
        .rules
        .push(scope_domain::repo_config::RepoConfigFileRule {
            path: "/internal".into(),
            view: ViewId::parse("private").unwrap(),
        });
    let first = clone_test_repo(&source, "request-publication-first", true);
    apply_first_push_from_staging_repo(&state, &first, config.clone()).await;

    create_public_request(
        &state,
        "req_publication_public",
        test_owner_id(),
        REQUEST_HEAD,
    )
    .await;
    create_owner_request(&state, "req_publication_private", REQUEST_HEAD).await;
    state
        .metadata
        .requests()
        .mutate_request_for_tests("req_publication_public", |request| {
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(4),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();

    fs::write(source.join("README.md"), "after\n").unwrap();
    run_git(Some(&source), &["add", "."], "stage publication update").unwrap();
    commit_all(&source, "update public README");
    let second = clone_test_repo(&source, "request-publication-second", true);
    let before = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let mut update = reviewed_update_from_staging_repo(
        &state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &second,
        &test_owner_id(),
        config,
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap();
    update.base_git_frontier = Some(Some(before.git_head.unwrap().frontier()));
    let accepted = persist_test_update(&state, update).await.unwrap();
    let repo = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let public_projection = scope_domain::projection::project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        repo.repo_config.views(),
        &ViewId::parse("public").unwrap(),
    );
    let expected_public_head = scope_git::projection_head_oid(&public_projection)
        .unwrap()
        .unwrap();
    assert_ne!(expected_public_head, accepted.head_oid);

    let app = router(state.clone());
    for uri in [
        "/v1/repos/owner/repo/requests/req_publication_public/state",
        "/v1/repos/owner/repo/requests",
        "/v1/repos/owner/repo/requests/queue?section=active",
        "/v1/repos/owner/repo/requests/req_publication_public",
    ] {
        let response = api_request(app.clone(), "GET", uri, None, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let body = response_json(response).await;
        let request = if body.get("requests").is_some() {
            assert_eq!(request_ids(&body), ["req_publication_public"]);
            if uri.ends_with("/requests") {
                &body["requests"][0]
            } else {
                &body["requests"][0]["request"]
            }
        } else if uri.ends_with("/state") {
            assert_eq!(body["viewer"], serde_json::Value::Null);
            &body["detail"]["request"]
        } else {
            &body["request"]
        };
        assert_eq!(
            request["mergeability"]["current_main_oid"],
            expected_public_head
        );
    }
    state
        .metadata
        .admin()
        .execute_for_tests("DELETE FROM scope_projection_read_models")
        .await
        .unwrap();
    let rebuilt = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/req_publication_public/state",
        None,
        None,
    )
    .await;
    assert_eq!(rebuilt.status(), StatusCode::OK);
    assert_eq!(
        response_json(rebuilt).await["detail"]["request"]["mergeability"]["current_main_oid"],
        expected_public_head
    );
    let hidden = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/req_publication_private",
        None,
        None,
    )
    .await;
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
    let private = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/req_publication_private",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(private.status(), StatusCode::OK);
    assert_eq!(
        response_json(private).await["request"]["mergeability"]["current_main_oid"],
        accepted.head_oid,
    );

    let started = api_request(
        app,
        "POST",
        "/v1/repos/owner/repo/requests",
        Some(&bearer_header()),
        Some(r#"{"name":"after-publication","view":"public"}"#),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    assert_eq!(
        response_json(started).await["request"]["change"]["main_ancestor_oid"],
        expected_public_head,
    );
}
