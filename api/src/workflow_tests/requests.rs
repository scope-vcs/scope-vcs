use super::*;

mod asks;
mod helpers;
mod queue;
mod queue_changes;
pub(super) use asks::open_ask;
pub(super) use helpers::{
    closed_fixture, create_owner_request, create_public_request, open_asked_request, open_fixture,
    start_private_request, start_private_request_resolving, start_test_request,
};

use scope_postgres::db::AddRequestInviteeCommand;

const REQUEST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
async fn request_list_pages_by_creation_time_and_continues_legacy_id_order() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    for (id, created) in [("req_a", 2), ("req_b", 3), ("req_d", 4), ("req_c", 4)] {
        helpers::create_owner_request_at(&state, id, REQUEST_HEAD, created).await;
    }
    open_fixture(&state, "req_a", 9, "Updated later", "").await;
    let app = router(state);
    let page = async |query: &str| {
        app.get(
            format!("/v1/repos/owner/repo/requests?{query}"),
            &bearer_header(),
        )
        .ok()
        .await
    };

    let first = page("limit=1").await;
    assert_eq!(request_ids(&first), ["req_c"]);
    let next = first["next_cursor"].as_str().unwrap();
    let last = page(&format!("cursor={next}")).await;
    assert_eq!(request_ids(&last), ["req_d", "req_b", "req_a"]);
    assert!(last["next_cursor"].is_null());

    let legacy = page("limit=1&cursor=v1:req_a").await;
    assert_eq!(request_ids(&legacy), ["req_b"]);
    let next = legacy["next_cursor"].as_str().unwrap();
    let last = page(&format!("cursor={next}")).await;
    assert_eq!(request_ids(&last), ["req_c", "req_d"]);

    for cursor in ["v2:4:req:c", "v2:9223372036854775808:req_a"] {
        let uri = format!("/v1/repos/owner/repo/requests?cursor={cursor}");
        assert_eq!(
            app.get(&uri, &bearer_header()).status().await,
            StatusCode::BAD_REQUEST,
            "{cursor}"
        );
    }
}

#[tokio::test]
async fn request_lists_and_queues_read_request_metadata() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let app = router(state.clone());

    for uri in [
        "/v1/repos/owner/repo/requests",
        "/v1/repos/owner/repo/requests/queue?section=unclaimed",
    ] {
        assert!(request_ids(&app.get(uri, None).ok().await).is_empty());
    }

    create_owner_request(&state, "req_metadata_head", REQUEST_HEAD).await;
    app.post(
        "/v1/repos/owner/repo/requests/req_metadata_head/submit",
        &bearer_header(),
        "{}",
    )
    .expect_status(StatusCode::OK)
    .await;

    let queue = app
        .get(
            "/v1/repos/owner/repo/requests/queue?section=active",
            &bearer_header(),
        )
        .ok()
        .await;
    assert_eq!(request_ids(&queue), ["req_metadata_head"]);
    let current_main_oid = queue["requests"][0]["request"]["mergeability"]["current_main_oid"]
        .as_str()
        .unwrap();
    assert_eq!(current_main_oid.len(), 40);
    assert!(
        current_main_oid
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
}

#[tokio::test]
async fn private_request_reads_use_the_native_main_head() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    seed_main(&state, "second", &[("/notes.md", "second\n")]).await;
    create_owner_request(&state, "req_native_head", REQUEST_HEAD).await;
    let repo = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let head_oid = crate::vcs::seed::main_base(&state, &repo, &view("private"))
        .await
        .unwrap()
        .main_oid;

    let body = state
        .get(
            "/v1/repos/owner/repo/requests/req_native_head",
            &bearer_header(),
        )
        .ok()
        .await;
    assert_eq!(
        body["request"]["mergeability"]["current_main_oid"],
        head_oid
    );
}

#[tokio::test]
async fn rejected_draft_merge_records_only_a_stable_failure() {
    let mut state = test_state_with_repo();
    cache_test_jwks(&state);
    create_owner_request(&state, "req_draft_merge", REQUEST_HEAD).await;
    let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
    state.product_analytics = analytics;

    state
        .post(
            "/v1/repos/owner/repo/requests/req_draft_merge/merge",
            &bearer_header(),
            None,
        )
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert_eq!(recording.event_names(), ["operation:failure"]);
    assert_eq!(
        recording.property(0, "operation"),
        Some(serde_json::Value::String("merge".into()))
    );
    assert_eq!(
        recording.property(0, "reason"),
        Some(serde_json::Value::String("conflict".into()))
    );
    assert_eq!(recording.property(0, "request_id"), None);

    state
        .post(
            "/v1/repos/owner/repo/requests/private-filename.rs/merge",
            &bearer_header(),
            None,
        )
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    assert_eq!(
        recording.event_names(),
        ["operation:failure", "operation:failure"]
    );
    assert_eq!(
        recording.property(1, "reason"),
        Some(serde_json::Value::String("not_found".into()))
    );
    assert_eq!(recording.property(1, "request_id"), None);

    let app = router(state.clone());
    submit_request(app.clone(), "req_draft_merge", &bearer_header()).await;
    app.post(
        "/v1/repos/owner/repo/requests/req_draft_merge/merge",
        &bearer_header(),
        None,
    )
    .expect_status(StatusCode::CONFLICT)
    .await;
    let names = recording.event_names();
    assert_eq!(names[2..], ["request:request_submit", "operation:failure"]);
    assert_eq!(recording.property(2, "source"), Some("web".into()));
    assert_eq!(recording.property(3, "source"), Some("web".into()));
    assert_eq!(
        recording.property(3, "request_id"),
        Some("req_draft_merge".into())
    );
    assert!(
        recording
            .property(3, "repository_id")
            .and_then(|id| id.as_str().map(|id| id.starts_with("repoi_")))
            .unwrap()
    );
}

#[tokio::test]
async fn request_reads_apply_one_viewer_aware_policy_across_lists_and_exact_surfaces() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let author_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "request_author");
    let invitee_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", "request_invitee");
    let unrelated_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", "request_unrelated");
    for user in [
        test_user(&author_id, "request-author", "request-author@example.com"),
        test_user(
            &invitee_id,
            "request-invitee",
            "request-invitee@example.com",
        ),
        test_user(
            &unrelated_id,
            "request-unrelated",
            "request-unrelated@example.com",
        ),
    ] {
        insert_test_user(&state, user).await;
    }

    create_public_request(&state, "req_never", author_id.clone(), REQUEST_HEAD).await;
    create_public_request(&state, "req_ready_public", author_id.clone(), REQUEST_HEAD).await;
    state
        .metadata
        .requests()
        .mutate_request_for_tests("req_ready_public", |request| {
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(4),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();
    create_owner_request(&state, "req_private_matrix", REQUEST_HEAD).await;
    state
        .metadata
        .requests()
        .add_request_invitee(AddRequestInviteeCommand {
            request_id: "req_never".to_string(),
            actor_user_id: author_id.clone(),
            target_handle: "request-invitee".to_string(),
            now_unix: 5,
        })
        .await
        .unwrap();

    let app = router(state);
    let anonymous_list = app.get("/v1/repos/owner/repo/requests", None).json().await;
    assert_eq!(request_ids(&anonymous_list), vec!["req_ready_public"]);
    assert_eq!(anonymous_list["requests"][0]["submitted_at_unix"], 4);

    let unrelated = bearer_header_for("request_unrelated", "request-unrelated@example.com");
    for suffix in [
        "req_never",
        "req_never/timeline",
        "req_never/activity",
        "req_never/presentation",
    ] {
        assert_eq!(
            app.get(
                format!("/v1/repos/owner/repo/requests/{suffix}"),
                &unrelated
            )
            .status()
            .await,
            StatusCode::NOT_FOUND
        );
    }
    for request_id in ["req_ready_public"] {
        assert_eq!(
            app.get(format!("/v1/repos/owner/repo/requests/{request_id}"), None)
                .status()
                .await,
            StatusCode::OK
        );
    }
    assert_eq!(
        app.get("/v1/repos/owner/repo/requests/req_private_matrix", None)
            .status()
            .await,
        StatusCode::NOT_FOUND
    );

    let invitee = bearer_header_for("request_invitee", "request-invitee@example.com");
    app.put(
        "/v1/repos/owner/repo/requests/req_never/presentation",
        &invitee,
        serde_json::json!({"expected_version": 0, "expected_revision_id": null, "presentation": null}),
    )
    .expect_status(StatusCode::FORBIDDEN)
    .await;
    let invitee_list = app
        .get("/v1/repos/owner/repo/requests", &invitee)
        .json()
        .await;
    assert_eq!(
        request_ids(&invitee_list),
        vec!["req_never", "req_ready_public"]
    );
    let invitee_detail = app
        .get("/v1/repos/owner/repo/requests/req_never", &invitee)
        .ok()
        .await;
    assert_eq!(
        invitee_detail["request"]["invitees"][0]["user"]["handle"],
        "request-invitee"
    );
    assert_eq!(
        invitee_detail["request"]["permissions"]["can_push_branch"],
        true
    );
    assert_eq!(
        invitee_detail["request"]["permissions"]["can_view_activity"],
        true
    );
    assert_eq!(
        invitee_detail["request"]["permissions"]["can_open_discussion"],
        true
    );
    assert_eq!(
        invitee_detail["request"]["permissions"]["can_edit_identity"],
        false
    );
    assert_eq!(
        invitee_detail["request"]["permissions"]["can_manage_invitees"],
        false
    );

    let maintainer_list = app
        .get("/v1/repos/owner/repo/requests", &bearer_header())
        .json()
        .await;
    assert_eq!(
        request_ids(&maintainer_list),
        vec!["req_private_matrix", "req_ready_public"]
    );
    for request_id in ["req_private_matrix"] {
        assert_eq!(
            app.get(
                format!("/v1/repos/owner/repo/requests/{request_id}"),
                &bearer_header()
            )
            .status()
            .await,
            StatusCode::OK
        );
    }
    for suffix in ["req_never", "req_never/timeline", "req_never/activity"] {
        assert_eq!(
            app.get(
                format!("/v1/repos/owner/repo/requests/{suffix}"),
                &bearer_header()
            )
            .status()
            .await,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        app.patch(
            "/v1/repos/owner/repo/requests/req_never",
            &bearer_header(),
            r#"{"title":"Maintainer must not see this"}"#
        )
        .status()
        .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post(
            "/v1/repos/owner/repo/requests/req_never/timeline",
            &bearer_header(),
            r#"{"body_markdown":"Maintainer must not see this","client_discussion_id":"hidden"}"#
        )
        .status()
        .await,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn invitee_routes_enforce_exact_handles_roles_leave_and_private_exclusion() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let author_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "invite_author");
    let invitee_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "invite_target");
    let other_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "invite_other");
    for user in [
        test_user(&author_id, "invite-author", "invite-author@example.com"),
        test_user(&invitee_id, "invite-target", "invite-target@example.com"),
        test_user(&other_id, "invite-other", "invite-other@example.com"),
    ] {
        insert_test_user(&state, user).await;
    }
    create_public_request(&state, "req_invites", author_id.clone(), REQUEST_HEAD).await;
    create_owner_request(&state, "req_private_invites", REQUEST_HEAD).await;
    let app = router(state.clone());
    let author = bearer_header_for("invite_author", "invite-author@example.com");
    let invitee = bearer_header_for("invite_target", "invite-target@example.com");

    let invitees = "/v1/repos/owner/repo/requests/req_invites/invitees";
    app.put(invitees, &author, r#"{"handle":"Invite-Target"}"#)
        .expect_status(StatusCode::NOT_FOUND)
        .await;

    let added = app
        .put(invitees, &author, r#"{"handle":"invite-target"}"#)
        .ok()
        .await;
    assert_eq!(added["invitee"]["user"]["handle"], "invite-target");
    assert_eq!(added["request"]["invitees"].as_array().unwrap().len(), 1);
    app.put(invitees, &invitee, r#"{"handle":"invite-other"}"#)
        .expect_status(StatusCode::FORBIDDEN)
        .await;

    app.delete(format!("{invitees}/me"), &invitee)
        .expect_status(StatusCode::OK)
        .await;
    assert_eq!(
        app.get("/v1/repos/owner/repo/requests/req_invites", &invitee)
            .status()
            .await,
        StatusCode::NOT_FOUND
    );

    state
        .metadata
        .requests()
        .mutate_request_for_tests("req_invites", |request| {
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(5),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = 5;
        })
        .await
        .unwrap();

    app.put(invitees, &bearer_header(), r#"{"handle":"invite-target"}"#)
        .expect_status(StatusCode::OK)
        .await;
    app.request(
        "DELETE",
        invitees,
        &bearer_header(),
        r#"{"handle":"invite-target"}"#,
    )
    .expect_status(StatusCode::OK)
    .await;

    app.put(
        "/v1/repos/owner/repo/requests/req_private_invites/invitees",
        &bearer_header(),
        r#"{"handle":"invite-target"}"#,
    )
    .expect_status(StatusCode::CONFLICT)
    .await;
}

fn request_ids(body: &serde_json::Value) -> Vec<&str> {
    body["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            entry.get("request").unwrap_or(entry)["id"]
                .as_str()
                .unwrap()
        })
        .collect()
}
