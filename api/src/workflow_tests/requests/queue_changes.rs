use super::*;

const SECTIONS: [&str; 4] = ["active", "unclaimed", "set_aside", "done"];

#[tokio::test]
async fn queue_bootstrap_matches_legacy_sections_for_each_viewer_and_isolates_private_requests() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let author_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", "bootstrap_author");
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            &author_id,
            "bootstrap-author",
            "bootstrap-author@example.com",
        ))
        .await
        .unwrap();
    for (index, id) in ["req_flow", "req_steady", "req_other"]
        .into_iter()
        .enumerate()
    {
        create_public_request(&state, id, author_id.clone(), REQUEST_HEAD).await;
        open_fixture(&state, id, 10 + index as u64, id, "public body").await;
    }
    create_owner_request(&state, "req_private", REQUEST_HEAD).await;
    open_fixture(&state, "req_private", 5, "Private", "private body").await;

    let app = router(state);
    let author = bearer_header_for("bootstrap_author", "bootstrap-author@example.com");
    let maintainer = bearer_header();

    for (label, bearer) in [
        ("maintainer", Some(maintainer.as_str())),
        ("author", Some(author.as_str())),
        ("anonymous", None),
    ] {
        let combined = expect_json(
            get(
                app.clone(),
                "/v1/repos/owner/repo/requests/queue/bootstrap",
                bearer,
            )
            .await,
            StatusCode::OK,
        )
        .await;
        for section in SECTIONS {
            let legacy = expect_json(
                get(
                    app.clone(),
                    &format!("/v1/repos/owner/repo/requests/queue?section={section}"),
                    bearer,
                )
                .await,
                StatusCode::OK,
            )
            .await;
            assert_eq!(
                request_ids(&combined[section]),
                request_ids(&legacy),
                "{label} {section}"
            );
            assert_eq!(
                combined[section]["next_attention_at_unix"],
                legacy["next_attention_at_unix"]
            );
        }
        if label != "maintainer" {
            let body = serde_json::to_string(&combined).unwrap();
            assert!(!body.contains("req_private"), "{label} leaked private row");
        }
    }
    let owner_view = expect_json(
        get(
            app,
            "/v1/repos/owner/repo/requests/queue/bootstrap",
            Some(&maintainer),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        request_ids(&owner_view["unclaimed"]),
        ["req_other", "req_steady", "req_flow"]
    );
    assert_eq!(request_ids(&owner_view["active"]), ["req_private"]);
}
