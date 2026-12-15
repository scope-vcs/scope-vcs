use super::*;

#[tokio::test]
async fn request_queue_enforces_section_visibility_order_search_and_stable_pagination() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let author_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "queue_author");
    let invitee_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "queue_invitee");
    for user in [
        test_user(&author_id, "queue-author", "queue-author@example.com"),
        test_user(&invitee_id, "queue-invitee", "queue-invitee@example.com"),
    ] {
        insert_test_user(&state, user).await;
    }

    for id in ["req_draft_author", "req_draft_invited"] {
        create_public_request(&state, id, author_id.clone(), REQUEST_HEAD).await;
    }
    create_owner_request(&state, "req_open_private", REQUEST_HEAD).await;
    create_owner_request(&state, "req_closed_private", REQUEST_HEAD).await;
    state
        .metadata
        .requests()
        .add_request_invitee(AddRequestInviteeCommand {
            request_id: "req_draft_invited".to_string(),
            actor_user_id: author_id.clone(),
            target_handle: "queue-invitee".to_string(),
            now_unix: 4,
        })
        .await
        .unwrap();

    create_public_request(&state, "req_open_high", author_id.clone(), REQUEST_HEAD).await;
    open_fixture(
        &state,
        "req_open_high",
        30,
        "Needle title",
        "public open body",
    )
    .await;
    create_public_request(&state, "req_open_early", author_id.clone(), REQUEST_HEAD).await;
    open_fixture(&state, "req_open_early", 10, "Early", "public open body").await;
    create_public_request(&state, "req_open_tie_a", author_id.clone(), REQUEST_HEAD).await;
    open_fixture(&state, "req_open_tie_a", 20, "Tie A", "public open body").await;
    create_public_request(&state, "req_open_tie_b", author_id.clone(), REQUEST_HEAD).await;
    open_fixture(&state, "req_open_tie_b", 20, "Tie B", "public open body").await;
    open_fixture(
        &state,
        "req_open_private",
        5,
        "Private needle",
        "private open needle",
    )
    .await;
    create_public_request(&state, "req_closed_old", author_id.clone(), REQUEST_HEAD).await;
    closed_fixture(
        &state,
        "req_closed_old",
        10,
        30,
        "Old public",
        "ordinary history",
    )
    .await;
    create_public_request(&state, "req_closed_new", author_id.clone(), REQUEST_HEAD).await;
    closed_fixture(
        &state,
        "req_closed_new",
        11,
        40,
        "New public",
        "needle history",
    )
    .await;
    closed_fixture(
        &state,
        "req_closed_private",
        12,
        50,
        "Private history",
        "needle history",
    )
    .await;
    create_public_request(&state, "req_closed_draft", author_id.clone(), REQUEST_HEAD).await;

    let app = router(state.clone());
    let queue = |query: &str| format!("/v1/repos/owner/repo/requests/queue?{query}");
    let author = bearer_header_for("queue_author", "queue-author@example.com");
    let invitee = bearer_header_for("queue_invitee", "queue-invitee@example.com");
    assert_eq!(
        app.delete("/v1/repos/owner/repo/requests/req_closed_draft", &author)
            .status()
            .await,
        StatusCode::OK
    );

    for section in ["active", "unclaimed", "set_aside", "done"] {
        let response = app
            .get(queue(&format!("section={section}")), None)
            .expect_status(StatusCode::OK)
            .await;
        if section == "unclaimed" {
            assert!(request_ids(&response_json(response).await).is_empty());
        }
    }

    let author_work = app.get(queue("section=active"), &author).json().await;
    assert!(request_ids(&author_work).contains(&"req_draft_author"));
    assert!(!request_ids(&author_work).contains(&"req_closed_draft"));
    let invitee_work = app.get(queue("section=active"), &invitee).json().await;
    assert_eq!(
        request_ids(&invitee_work),
        [
            "req_open_high",
            "req_open_tie_a",
            "req_open_tie_b",
            "req_open_early",
            "req_draft_invited"
        ]
    );
    let maintainer_work = app
        .get(queue("section=active"), &bearer_header())
        .json()
        .await;
    assert!(!request_ids(&maintainer_work).contains(&"req_draft_author"));

    let first = app
        .get(queue("section=unclaimed&limit=2"), &bearer_header())
        .json()
        .await;
    assert_eq!(request_ids(&first), ["req_open_high", "req_open_tie_a"]);
    assert_eq!(first["requests"][0]["author_record"]["kind"], "history");
    assert_eq!(first["requests"][0]["author_record"]["other_open"], 3);
    assert_eq!(first["requests"][0]["author_record"]["closed"], 2);
    assert_eq!(
        invitee_work["requests"][0].get("author_record"),
        Some(&serde_json::Value::Null)
    );
    for (viewer, record) in [
        (
            bearer_header(),
            first["requests"][0]["author_record"].clone(),
        ),
        (invitee.clone(), serde_json::Value::Null),
    ] {
        let request_state = app
            .get("/v1/repos/owner/repo/requests/req_open_high/state", &viewer)
            .json()
            .await;
        assert_eq!(request_state["detail"]["author"]["handle"], "queue-author");
        assert_eq!(request_state["detail"].get("author_record"), Some(&record));
    }
    let cursor = first["next_cursor"].as_str().unwrap();
    create_public_request(
        &state,
        "req_open_new_priority",
        author_id.clone(),
        REQUEST_HEAD,
    )
    .await;
    open_fixture(
        &state,
        "req_open_new_priority",
        31,
        "New priority",
        "created after cursor",
    )
    .await;
    create_public_request(&state, "req_open_new_tail", author_id.clone(), REQUEST_HEAD).await;
    open_fixture(
        &state,
        "req_open_new_tail",
        32,
        "New tail",
        "created after cursor",
    )
    .await;
    let second = app
        .get(
            queue(&format!("section=unclaimed&limit=2&cursor={cursor}")),
            &bearer_header(),
        )
        .json()
        .await;
    assert_eq!(request_ids(&second), ["req_open_tie_b", "req_open_early"]);
    assert!(second["next_cursor"].is_null());

    let closed = app.get(queue("section=done"), None).json().await;
    assert_eq!(request_ids(&closed), ["req_closed_new", "req_closed_old"]);
    for (search, expected) in [
        ("req+closed+old", vec!["req_closed_old"]),
        ("req-closed-old", vec!["req_closed_old"]),
        ("req-closed-private", vec![]),
    ] {
        let searched = app
            .get(queue(&format!("section=done&search={search}")), None)
            .json()
            .await;
        assert_eq!(request_ids(&searched), expected, "{search}");
    }
    for section in ["set_aside", "unclaimed"] {
        assert!(
            request_ids(
                &app.get(queue(&format!("section={section}")), None)
                    .json()
                    .await
            )
            .is_empty(),
            "{section} holds nothing for readers"
        );
    }
    let maintainer_closed = app
        .get(queue("section=done"), &bearer_header())
        .json()
        .await;
    assert_eq!(
        request_ids(&maintainer_closed),
        ["req_closed_private", "req_closed_new", "req_closed_old"]
    );

    for (section, expected) in [
        ("unclaimed", vec!["req_open_high"]),
        ("done", vec!["req_closed_private", "req_closed_new"]),
    ] {
        let searched = app
            .get(
                queue(&format!("section={section}&search=needle")),
                &bearer_header(),
            )
            .json()
            .await;
        assert_eq!(request_ids(&searched), expected);
    }

    for uri in [
        queue("section=set_aside&cursor=invalid"),
        queue("section=active&cursor=invalid"),
        queue(&format!("section=active&search={}", "a".repeat(201))),
        queue("section=unknown"),
    ] {
        assert_eq!(
            app.get(&uri, &bearer_header()).status().await,
            StatusCode::BAD_REQUEST
        );
    }

    let public_repo = app.get("/v1/repos/owner/repo", None).json().await;
    assert_eq!(public_repo["open_request_count"], 6);
    let maintainer_repo = app
        .get("/v1/repos/owner/repo", &bearer_header())
        .json()
        .await;
    assert_eq!(maintainer_repo["open_request_count"], 7);
}
