use super::*;
use scope_domain::views::ViewId;

#[tokio::test]
async fn public_request_reads_and_start_use_current_head_before_projection_rebuild() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_test_file_zones(&state, &[("/internal/**", "private")]).await;
    seed_main(
        &state,
        "initial public and private content",
        &[
            ("/README.md", "before\n"),
            ("/internal/notes.md", "private\n"),
        ],
    )
    .await;
    let public_head_before = view_main(&state, "public").await;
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

    seed_main(&state, "update public README", &[("/README.md", "after\n")]).await;
    let expected_public_head = view_main(&state, "public").await;
    let accepted_head = view_main(&state, "private").await;
    assert_ne!(expected_public_head, public_head_before);
    assert_ne!(expected_public_head, accepted_head);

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
        accepted_head,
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

async fn view_main(state: &AppState, view: &str) -> String {
    let repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    crate::vcs::seed::main_base(state, &repo, &ViewId::parse(view).unwrap())
        .await
        .unwrap()
        .main_oid
}
