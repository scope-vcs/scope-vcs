use super::super::native_vcs::{Native, owner};
use super::*;
use scope_domain::requests::RecordWorkingRequestUploadInput;
use serde_json::json;

async fn asked_draft() -> Native {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    open_asked_request(&state).await;
    let native = Native::of(state);
    native
        .app
        .post(
            "/v1/repos/owner/repo/requests/r-1/change",
            &owner(),
            json!({"name": "retry"}),
        )
        .ok()
        .await;
    native
}

#[tokio::test]
async fn request_presentation_of_a_released_draft_stays_private_without_a_revision() {
    let native = asked_draft().await;
    let app = &native.app;
    let author = owner();
    let path = "/v1/repos/owner/repo/requests/r-1/presentation";
    let mut edit = json!({
        "expected_version": app.get(path, &author).ok().await["version"],
        "expected_revision_id": null,
        "presentation": {"html": "<script>retry()</script>"},
    });
    app.put(path, &author, &edit)
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    edit["presentation"]["html"] = json!("<p>Private plan</p>");
    app.put(path, &author, &edit).ok().await;
    let draft = app.get(path, &author).ok().await;
    assert!(draft["presentation"].is_object());
    edit["expected_version"] = draft["version"].clone();
    app.delete("/v1/repos/owner/repo/requests/r-1/work", &author)
        .ok()
        .await;
    app.put(path, &author, &edit)
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert!(app.get(path, None).ok().await["presentation"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_presentation_tracks_revisions_and_merge_requires_current_head_and_access() {
    let native = asked_draft().await;
    let app = &native.app;
    let author = owner();
    let reviewer = add_test_member(
        &native.state,
        ("user_reviewer", "reviewer", "reviewer@example.com"),
        member_permissions(true, false),
    )
    .await;
    let path = "/v1/repos/owner/repo/requests/r-1/presentation";
    let revise = async |bytes: &[u8]| {
        native
            .revise_files(("public", &author), "req_asked", &[("/retry.md", bytes)])
            .await
    };
    let first = revise(b"one").await;
    let mut events = native.state.repo_events.subscribe(TEST_REPO_ID);
    let mut edit = json!({
        "expected_version": app.get(path, &author).ok().await["version"],
        "expected_revision_id": first.revision_id,
        "presentation": {
            "html": "<scope-visual name=\"retry\"/>",
            "visuals": {"retry": "<script>retry()</script>"},
        },
    });
    let mut loose = edit.clone();
    loose["presentation"]["html"] =
        json!("<scope-visual name=\"retry\"/><scope-media id=\"att_loose\"/>");
    app.put(path, &author, &loose)
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    app.put(path, &reviewer, &loose)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    let published = app.put(path, &author, &edit).ok().await;
    assert!(matches!(
        events.try_recv().unwrap().event.kind,
        crate::repo_events::RepoChangeKind::RequestStateChanged { request_id, .. } if request_id == "req_asked"
    ));
    let hidden = app.get(path, None).ok().await;
    assert!(hidden["presentation"].is_null() && hidden["revision_id"].is_null());
    native.submit(&author, "req_asked").await;
    assert_eq!(app.get(path, None).ok().await, published);
    assert_eq!(published["presentation"], edit["presentation"]);
    app.put(path, &author, &edit)
        .expect_status(StatusCode::CONFLICT)
        .await;

    let second = revise(b"two").await;
    let stale = app.get(path, None).ok().await;
    assert_eq!(stale["revision_id"], second.revision_id);
    assert_eq!(stale["version"], published["version"]);
    assert!(stale["presentation"].is_null());
    edit["expected_version"] = stale["version"].clone();
    app.put(path, &author, &edit)
        .expect_status(StatusCode::CONFLICT)
        .await;
    edit["expected_revision_id"] = json!(second.revision_id);
    let updated = app.put(path, &author, &edit).ok().await;
    edit["expected_version"] = updated["version"].clone();
    edit["presentation"] = json!(null);
    app.put(path, &author, &edit).ok().await;
    let cleared = app.get(path, None).ok().await;
    assert!(cleared["presentation"].is_null());
    assert_ne!(cleared["version"], updated["version"]);

    native.state.check_refreshes.settled().await;
    let main_before = native_main_oid(&native.state).await;
    let merge = |actor: &str, head: &str| {
        app.post(
            "/v1/repos/owner/repo/requests/req_asked/merge",
            actor,
            json!({"expected_head_oid": head}),
        )
    };
    merge(&reviewer, &first.head_oid)
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert_eq!(native_main_oid(&native.state).await, main_before);

    let current = app
        .get("/v1/repos/owner/repo/requests/r-1", &reviewer)
        .ok()
        .await;
    assert_eq!(current["request"]["permissions"]["can_merge"], true);
    let reviewer_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_reviewer");
    app.delete(
        format!("/v1/repos/owner/repo/members/{reviewer_id}"),
        &author,
    )
    .ok()
    .await;
    merge(&reviewer, &second.head_oid)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    assert_eq!(native_main_oid(&native.state).await, main_before);

    merge(&author, &second.head_oid).ok().await;
    assert_eq!(native.main_file("/retry.md").await, Some(b"two".to_vec()));
}

#[tokio::test]
async fn an_asked_request_shows_its_ask_to_everyone_and_its_draft_change_to_its_author() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    open_asked_request(&state).await;
    let requests = state.metadata.requests();
    let app = router(state.clone());
    let owner = bearer_header();
    let state_path = "/v1/repos/owner/repo/requests/req_asked/state";

    let detail = &app.get(state_path, None).ok().await["detail"];
    assert_eq!(detail["asker"]["kind"], "github");
    assert_eq!(detail["asker"]["account"]["login"], "tomasz-k");
    assert_eq!(detail["request"]["handle"], "r-1");
    assert_eq!(
        detail["request"]["ask"]["origin"],
        serde_json::json!({
            "kind": "github_issue",
            "github_issue_number": 142,
            "source_url": "https://github.com/owner/repo/issues/142",
        })
    );
    assert_eq!(detail["request"]["change"], serde_json::Value::Null);
    assert_eq!(detail["request"]["mergeability"]["status"], "NoChangeYet");

    let request = &app
        .post(
            "/v1/repos/owner/repo/requests/gh-142/change",
            &owner,
            r#"{"name":"login-timeout"}"#,
        )
        .ok()
        .await["request"];
    assert_eq!(request["id"], "req_asked");
    assert_eq!(request["change"]["branch_name"], "login-timeout");
    assert_eq!(request["author_user_id"], test_owner_id());
    assert_eq!(request["permissions"]["can_push_branch"], true);
    assert_eq!(
        app.get("/v1/repos/owner/repo/requests/gh-142", &owner)
            .ok()
            .await["request"]["id"],
        "req_asked"
    );
    let mut unreadable = Vec::new();
    for reference in ["gh-999", "req_missing"] {
        let path = format!("/v1/repos/owner/missing/requests/{reference}");
        unreadable.push(app.get(path, None).expect(StatusCode::NOT_FOUND).await);
    }
    assert_eq!(unreadable[0], unreadable[1]);
    for oversized in ["r-18446744073709551615", "gh-18446744073709551615"] {
        let path = format!("/v1/repos/owner/repo/requests/{oversized}");
        assert_eq!(
            app.get(path, None).status().await,
            StatusCode::NOT_FOUND,
            "{oversized}"
        );
    }

    requests
        .record_working_request_upload(RecordWorkingRequestUploadInput {
            request_id: "req_asked".to_string(),
            actor_user_id: test_owner_id(),
            expected_old_head_oid: None,
            new_head_oid: "b".repeat(40),
            now_unix: unix_now(),
        })
        .await
        .unwrap();
    let visitor = app.get(state_path, None).ok().await;
    assert_eq!(
        visitor["detail"]["request"]["mergeability"]["status"],
        "Draft"
    );
    assert_eq!(
        visitor["detail"]["request"]["permissions"]["can_read_change"],
        false
    );
    assert_eq!(
        visitor["detail"]["request"]["change"]["head_oid"],
        visitor["detail"]["request"]["change"]["main_ancestor_oid"]
    );
    assert_eq!(
        visitor["detail"]["request"]["change"]["pushed_at_unix"],
        serde_json::Value::Null
    );
    app.get("/v1/repos/owner/repo/requests/req_asked/changes", None)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    assert_eq!(
        app.get(state_path, &owner).ok().await["detail"]["request"]["permissions"]["can_read_change"],
        true
    );

    let close_path = "/v1/repos/owner/repo/requests/req_asked";
    app.delete(close_path, &owner)
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    let closed = app
        .delete(format!("{close_path}?reason=not_planned"), &owner)
        .ok()
        .await;
    assert_eq!(closed["deleted"], false);
    assert_eq!(closed["request"]["state"], "Closed");
    assert_eq!(closed["request"]["close_reason"], "not_planned");
    let activity = app
        .get(
            "/v1/repos/owner/repo/requests/req_asked/activity?latest=true",
            None,
        )
        .ok()
        .await;
    assert_eq!(
        activity["events"].as_array().unwrap().last().unwrap()["payload"]["Closed"]["head_oid"],
        visitor["detail"]["request"]["change"]["main_ancestor_oid"]
    );
}

pub(crate) async fn open_ask(
    app: &axum::Router,
    bearer: &str,
    title: &str,
    view: Option<&str>,
) -> Response {
    let body = serde_json::json!({ "title": title, "text_markdown": "", "view": view });
    app.post("/v1/repos/owner/repo/requests/asks", bearer, body)
        .await
}

async fn revise_request(native: &Native, request_id: &str, path: &str, branch: &str) {
    let contents = format!("{branch}\n");
    native
        .revise_files(
            ("private", &owner()),
            request_id,
            &[(path, contents.as_bytes())],
        )
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_ask_graduates_through_its_handle_and_closes_when_its_resolving_request_merges() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let app = router(state.clone());
    let native = Native {
        state: state.clone(),
        app: app.clone(),
    };
    let owner = bearer_header();
    let detail = async |reference: &str| {
        app.get(
            format!("/v1/repos/{TEST_REPO_ID}/requests/{reference}"),
            &owner,
        )
        .ok()
        .await
    };

    let graduating = open_ask(&app, &owner, "Retry flaky uploads", Some("private")).await;
    let graduating = expect_json(graduating, StatusCode::OK).await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        app.post(
            format!("/v1/repos/{TEST_REPO_ID}/requests/r-1/change"),
            &owner,
            r#"{"name":"retry-uploads"}"#,
        )
        .ok()
        .await["request"]["id"],
        graduating.as_str()
    );
    revise_request(&native, &graduating, "/retry.md", "retry-uploads").await;
    submit_request(app.clone(), &graduating, &owner).await;
    let graduated = detail("r-1").await;
    assert_eq!(graduated["request"]["state"], "Open");
    assert_eq!(graduated["request"]["handle"], "r-1");
    assert_eq!(
        graduated["request"]["change"]["branch_name"],
        "retry-uploads"
    );

    let resolved = open_ask(
        &app,
        &owner,
        "Uploads drop on slow networks",
        Some("private"),
    )
    .await;
    assert_eq!(
        expect_json(resolved, StatusCode::OK).await["request"]["handle"],
        "r-2"
    );
    let public_ask = open_ask(&app, &owner, "Public ask stays open", Some("public")).await;
    assert_eq!(
        expect_json(public_ask, StatusCode::OK).await["request"]["handle"],
        "r-3"
    );
    let fix_id =
        super::start_private_request_resolving(&state, "upload-timeout", None, &["r-2", "r-3"])
            .await;
    revise_request(&native, &fix_id, "/timeout.md", "upload-timeout").await;
    submit_request(app.clone(), &fix_id, &owner).await;
    let backlog = app
        .get(format!("/v1/repos/{TEST_REPO_ID}/requests/backlog"), &owner)
        .ok()
        .await["requests"]
        .clone();
    assert_eq!(backlog.as_array().unwrap().len(), 2);
    let r2 = backlog
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["handle"] == "r-2")
        .unwrap();
    assert_eq!(r2["resolving_total"], 1);
    assert_eq!(r2["resolving_merged"], 0);

    assert_eq!(
        app.post(
            format!("/v1/repos/{TEST_REPO_ID}/requests/{fix_id}/merge"),
            &owner,
            None,
        )
        .ok()
        .await["request"]["state"],
        "Merged"
    );
    let closed = detail("r-2").await;
    assert_eq!(closed["request"]["state"], "Closed");
    assert_eq!(closed["request"]["close_reason"], "completed");
    assert_eq!(
        closed["resolution_rollup"],
        serde_json::json!({ "total": 1, "merged": 1, "open": 0 })
    );
    let still_asked = detail("r-3").await;
    assert_eq!(still_asked["request"]["state"], "Asked");
    assert_eq!(
        still_asked["request"]["closed_by_user_id"],
        serde_json::Value::Null
    );
    assert_eq!(detail("r-1").await["request"]["state"], "Open");
    assert_eq!(
        native.main_file("/timeout.md").await,
        Some(b"upload-timeout\n".to_vec())
    );
    assert_eq!(native.main_file("/retry.md").await, None);
}
