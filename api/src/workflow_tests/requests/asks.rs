use super::*;
use scope_domain::requests::RecordWorkingRequestUploadInput;

#[tokio::test]
async fn an_asked_request_shows_its_ask_to_everyone_and_its_draft_change_to_its_author() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    open_asked_request(&state).await;
    let requests = state.metadata.requests();
    let app = router(state.clone());
    let owner = bearer_header();
    let state_path = "/v1/repos/owner/repo/requests/req_asked/state";

    let read = api_request(app.clone(), "GET", state_path, None, None).await;
    let detail = &expect_json(read, StatusCode::OK).await["detail"];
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

    let attached = api_request(
        app.clone(),
        "POST",
        "/v1/repos/owner/repo/requests/gh-142/change",
        Some(&owner),
        Some(r#"{"name":"login-timeout"}"#),
    )
    .await;
    let request = &expect_json(attached, StatusCode::OK).await["request"];
    assert_eq!(request["id"], "req_asked");
    assert_eq!(request["change"]["branch_name"], "login-timeout");
    assert_eq!(request["author_user_id"], test_owner_id());
    assert_eq!(request["permissions"]["can_push_branch"], true);
    let by_handle = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/gh-142",
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        expect_json(by_handle, StatusCode::OK).await["request"]["id"],
        "req_asked"
    );
    let mut unreadable = Vec::new();
    for reference in ["gh-999", "req_missing"] {
        let path = format!("/v1/repos/owner/missing/requests/{reference}");
        let response = api_request(app.clone(), "GET", &path, None, None).await;
        unreadable.push(expect_json(response, StatusCode::NOT_FOUND).await);
    }
    assert_eq!(unreadable[0], unreadable[1]);
    for oversized in ["r-18446744073709551615", "gh-18446744073709551615"] {
        let path = format!("/v1/repos/owner/repo/requests/{oversized}");
        let response = api_request(app.clone(), "GET", &path, None, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{oversized}");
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
    let visitor = api_request(app.clone(), "GET", state_path, None, None).await;
    let visitor = expect_json(visitor, StatusCode::OK).await;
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
    let changes = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/req_asked/changes",
        None,
        None,
    )
    .await;
    assert_eq!(changes.status(), StatusCode::NOT_FOUND);
    let author = api_request(app.clone(), "GET", state_path, Some(&owner), None).await;
    assert_eq!(
        expect_json(author, StatusCode::OK).await["detail"]["request"]["permissions"]["can_read_change"],
        true
    );

    let close_path = "/v1/repos/owner/repo/requests/req_asked";
    let refused = api_request(app.clone(), "DELETE", close_path, Some(&owner), None).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let closed = api_request(
        app.clone(),
        "DELETE",
        &format!("{close_path}?reason=not_planned"),
        Some(&owner),
        None,
    )
    .await;
    let closed = expect_json(closed, StatusCode::OK).await;
    assert_eq!(closed["deleted"], false);
    assert_eq!(closed["request"]["state"], "Closed");
    assert_eq!(closed["request"]["close_reason"], "not_planned");
    let activity = api_request(
        app,
        "GET",
        "/v1/repos/owner/repo/requests/req_asked/activity?latest=true",
        None,
        None,
    )
    .await;
    let activity = expect_json(activity, StatusCode::OK).await;
    assert_eq!(
        activity["events"].as_array().unwrap().last().unwrap()["payload"]["Closed"]["head_oid"],
        visitor["detail"]["request"]["change"]["main_ancestor_oid"]
    );
}

async fn open_ask(app: &axum::Router, bearer: &str, title: &str, view: Option<&str>) -> Response {
    let body = serde_json::json!({ "title": title, "text_markdown": "", "view": view });
    api_request(
        app.clone(),
        "POST",
        "/v1/repos/owner/repo/requests/asks",
        Some(bearer),
        Some(&body.to_string()),
    )
    .await
}

#[tokio::test]
async fn native_asks_open_only_in_readable_views_within_the_public_limit_and_close_by_their_asker()
{
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let asker_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "native_asker");
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            &asker_id,
            "native-asker",
            "native-asker@example.com",
        ))
        .await
        .unwrap();
    let app = router(state.clone());
    let owner = bearer_header();
    let asker = bearer_header_for("native_asker", "native-asker@example.com");

    let private = open_ask(&app, &owner, "Rotate the signing key", Some("private")).await;
    let private = expect_json(private, StatusCode::OK).await["request"].clone();
    assert_eq!(private["handle"], "r-1");
    assert_eq!(private["state"], "Asked");
    assert_eq!(private["change"], serde_json::Value::Null);
    assert_eq!(private["ask"]["origin"]["kind"], "native");
    let refused = open_ask(&app, &asker, "Peek at private work", Some("private")).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    for (index, status) in [
        StatusCode::OK,
        StatusCode::OK,
        StatusCode::OK,
        StatusCode::CONFLICT,
    ]
    .into_iter()
    .enumerate()
    {
        let opened = open_ask(&app, &asker, &format!("Public ask {index}"), None).await;
        assert_eq!(opened.status(), status, "public ask {index}");
    }

    let detail = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/requests/r-2",
        None,
        None,
    )
    .await;
    let detail = expect_json(detail, StatusCode::OK).await;
    assert_eq!(detail["request"]["view"], "public");
    assert_eq!(detail["asker"]["kind"], "user");
    assert_eq!(detail["asker"]["user"]["id"], asker_id.as_str());
    assert_eq!(
        detail["resolution_rollup"],
        serde_json::json!({ "total": 0, "merged": 0, "open": 0 })
    );
    let backlog = async |bearer: Option<&str>| {
        let read = api_request(
            app.clone(),
            "GET",
            "/v1/repos/owner/repo/requests/backlog?sort=newest",
            bearer,
            None,
        )
        .await;
        expect_json(read, StatusCode::OK).await["requests"].clone()
    };
    let seen_by_asker = backlog(Some(asker.as_str())).await;
    let handles = seen_by_asker
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["handle"].as_str().unwrap().to_string(),
                item["can_close"].as_bool().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        handles,
        [
            ("r-4".to_string(), true),
            ("r-3".to_string(), true),
            ("r-2".to_string(), true)
        ]
    );
    assert_eq!(seen_by_asker[0]["asker"]["user"]["id"], asker_id.as_str());
    assert_eq!(seen_by_asker[0]["origin"]["kind"], "native");
    assert_eq!(
        backlog(Some(owner.as_str()))
            .await
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let closed = api_request(
        app.clone(),
        "DELETE",
        "/v1/repos/owner/repo/requests/r-2?reason=not_planned",
        Some(&asker),
        None,
    )
    .await;
    assert_eq!(
        expect_json(closed, StatusCode::OK).await["request"]["state"],
        "Closed"
    );
    let hidden = api_request(
        app,
        "DELETE",
        "/v1/repos/owner/repo/requests/r-1?reason=not_planned",
        Some(&asker),
        None,
    )
    .await;
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
}

async fn push_from_main(state: &AppState, source: &FsPath, branch: &str, file: &str) {
    let (origin, _server) = spawn_test_server(state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(source, &remote, &bearer_header());
    run_git(
        Some(source),
        &["fetch", &remote, DEFAULT_GIT_BRANCH],
        "fetch main",
    )
    .unwrap();
    run_git(
        Some(source),
        &["checkout", "--detach", "FETCH_HEAD"],
        "pick main",
    )
    .unwrap();
    fs::write(source.join(file), format!("{branch}\n")).unwrap();
    run_git(Some(source), &["add", "-A"], "stage change").unwrap();
    commit_all(source, branch);
    run_git(
        Some(source),
        &["push", &remote, &format!("HEAD:refs/heads/{branch}")],
        "push request branch",
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_ask_graduates_through_its_handle_and_closes_when_its_resolving_request_merges() {
    let (state, source, _head) =
        super::super::push_intent_completion::published_git_fixture("native-ask-lifecycle").await;
    let app = router(state.clone());
    let owner = bearer_header();
    let detail = async |reference: &str| {
        let read = api_request(
            app.clone(),
            "GET",
            &format!("/v1/repos/{TEST_REPO_ID}/requests/{reference}"),
            Some(&owner),
            None,
        )
        .await;
        expect_json(read, StatusCode::OK).await
    };

    let graduating = open_ask(&app, &owner, "Retry flaky uploads", Some("private")).await;
    let graduating = expect_json(graduating, StatusCode::OK).await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let attached = api_request(
        app.clone(),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/r-1/change"),
        Some(&owner),
        Some(r#"{"name":"retry-uploads"}"#),
    )
    .await;
    assert_eq!(
        expect_json(attached, StatusCode::OK).await["request"]["id"],
        graduating.as_str()
    );
    push_from_main(&state, &source, "retry-uploads", "retry.md").await;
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
    push_from_main(&state, &source, "upload-timeout", "timeout.md").await;
    submit_request(app.clone(), &fix_id, &owner).await;
    let backlog = api_request(
        app.clone(),
        "GET",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/backlog"),
        Some(&owner),
        None,
    )
    .await;
    let backlog = expect_json(backlog, StatusCode::OK).await["requests"].clone();
    assert_eq!(backlog.as_array().unwrap().len(), 2);
    let r2 = backlog
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["handle"] == "r-2")
        .unwrap();
    assert_eq!(r2["resolving_total"], 1);
    assert_eq!(r2["resolving_merged"], 0);

    let merged = api_request(
        app.clone(),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{fix_id}/merge"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(
        expect_json(merged, StatusCode::OK).await["request"]["state"],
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
}
