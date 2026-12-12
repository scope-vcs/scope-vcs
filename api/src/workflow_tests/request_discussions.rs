use super::*;
use tokio_stream::StreamExt;

#[tokio::test]
async fn threaded_discussion_http_workflow_preserves_activity_and_read_contracts() {
    let mut state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
    state.product_analytics = analytics;
    let app = router(state.clone());
    let bearer = bearer_header();
    let started = app
        .post(
            "/v1/repos/owner/repo/requests",
            &bearer,
            r#"{"name":"fix-parser-crash","view":"public"}"#,
        )
        .ok()
        .await;
    let request_id = started["request"]["id"].as_str().unwrap();
    let base = format!("/v1/repos/owner/repo/requests/{request_id}");

    app.post(
        format!("{base}/timeline"),
        None,
        r#"{"body_markdown":"No auth","client_discussion_id":"anonymous"}"#,
    )
    .expect_status(StatusCode::UNAUTHORIZED)
    .await;

    let identity = app
        .patch(
            &base,
            &bearer,
            r###"{"title":"Fix parser ownership","description_markdown":"## Intent\nFix parser ownership."}"###,
        )
        .ok()
        .await;
    assert_eq!(identity["request"]["title"], "Fix parser ownership");
    assert_eq!(
        identity["request"]["description_markdown"],
        "## Intent\nFix parser ownership."
    );

    app.patch(&base, &bearer, "{}")
        .expect_status(StatusCode::BAD_REQUEST)
        .await;

    app.patch(&base, &bearer, r###"{"title":"Fix parser ownership"}"###)
        .expect_status(StatusCode::CONFLICT)
        .await;

    let events = app
        .get("/v1/repos/owner/repo/events", &bearer)
        .expect_status(StatusCode::OK)
        .await;
    let mut event_stream = events.into_body().into_data_stream();
    let connected = event_stream.next().await.unwrap().unwrap();
    assert!(
        String::from_utf8(connected.to_vec())
            .unwrap()
            .contains("Synced")
    );

    let created = app
        .post(
            format!("{base}/timeline"),
            &bearer,
            r#"{"body_markdown":"Who owns parser recovery?","client_discussion_id":"root-1"}"#,
        )
        .ok()
        .await;
    let discussion_id = created["discussion"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["discussion"]["client_discussion_id"], "root-1");
    assert_eq!(created["discussion"]["unread_count"], 0);
    let targeted = tokio::time::timeout(std::time::Duration::from_secs(5), event_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let targeted = String::from_utf8(targeted.to_vec()).unwrap();
    assert!(targeted.contains("RequestTimelineChanged"));
    assert!(targeted.contains(&discussion_id));
    assert!(targeted.contains(request_id));

    let retried = app
        .post(
            format!("{base}/timeline"),
            &bearer,
            r#"{"body_markdown":"Who owns parser recovery?","client_discussion_id":"root-1"}"#,
        )
        .ok()
        .await;
    assert_eq!(retried["discussion"]["id"], discussion_id);
    assert_eq!(
        recording
            .event_names()
            .into_iter()
            .filter(|name| *name == "discussion:discussion_create")
            .count(),
        1
    );

    let reply = app
        .post(
            format!("{base}/threads/{discussion_id}/replies"),
            &bearer,
            r#"{"body_markdown":"The parser module should own it.","client_reply_id":"reply-1","reply_to_reply_id":null,"wait_after_reply":false}"#,
        )
        .ok()
        .await;
    assert_eq!(reply["discussion"]["reply_count"], 1);
    assert_eq!(reply["discussion"]["unread_count"], 0);
    let first_reply_id = reply["reply"]["id"].as_str().unwrap().to_string();
    let first_reply_position = reply["reply"]["position"].as_u64().unwrap();
    assert_eq!(
        reply["discussion"]["read_through_position"],
        first_reply_position
    );
    assert!(reply["reply"]["reply_to"].is_null());
    assert!(reply["reply"].get("child_reply_count").is_none());
    assert!(reply["reply"].get("can_reply").is_none());

    app.post(
        format!("{base}/threads/{discussion_id}/replies"),
        &bearer,
        r#"{"body_markdown":"The parser module should own it.","client_reply_id":"reply-1","reply_to_reply_id":null,"wait_after_reply":false}"#,
    )
    .expect_status(StatusCode::OK)
    .await;
    assert_eq!(
        recording
            .event_names()
            .into_iter()
            .filter(|name| *name == "discussion:reply_create")
            .count(),
        1
    );

    let exact_reply = app
        .get(
            format!("{base}/threads/{discussion_id}/replies?reply={first_reply_id}"),
            &bearer,
        )
        .ok()
        .await;
    assert_eq!(exact_reply["next_before_position"], serde_json::Value::Null);
    assert_eq!(exact_reply["replies"].as_array().unwrap().len(), 1);
    assert_eq!(exact_reply["replies"][0]["id"], first_reply_id);

    let missing_reply = app
        .get(
            format!("{base}/threads/{discussion_id}/replies?reply=missing"),
            &bearer,
        )
        .ok()
        .await;
    assert_eq!(missing_reply["replies"].as_array().unwrap().len(), 0);

    let resolved = app
        .post(
            format!("{base}/threads/{discussion_id}/resolve"),
            &bearer,
            None,
        )
        .ok()
        .await;
    assert_eq!(resolved["discussion"]["status"], "Resolved");
    assert_eq!(resolved["discussion"]["unread_count"], 0);

    app.post(
        format!("{base}/threads/{discussion_id}/replies"),
        &bearer,
        r#"{"body_markdown":"One more point.","client_reply_id":"reply-rejected","reply_to_reply_id":null,"wait_after_reply":false}"#,
    )
    .expect_status(StatusCode::CONFLICT)
    .await;

    let reopened = app
        .post(
            format!("{base}/threads/{discussion_id}/reopen-and-reply"),
            &bearer,
            format!(
                r#"{{"body_markdown":"One more point.","client_reply_id":"reply-2","reply_to_reply_id":"{first_reply_id}","wait_after_reply":false}}"#
            ),
        )
        .ok()
        .await;
    assert_eq!(reopened["discussion"]["status"], "Open");
    assert_eq!(reopened["discussion"]["reply_count"], 2);
    assert_eq!(reopened["discussion"]["unread_count"], 0);
    assert_eq!(reopened["reply"]["reply_to"]["id"], first_reply_id);
    assert_eq!(
        reopened["reply"]["reply_to"]["position"],
        first_reply_position
    );
    assert_eq!(
        reopened["reply"]["reply_to"]["body_markdown"],
        "The parser module should own it."
    );
    let through_position = reopened["reply"]["position"].as_u64().unwrap();
    assert_eq!(
        reopened["discussion"]["read_through_position"],
        through_position
    );

    let read = app
        .put(
            format!("{base}/threads/{discussion_id}/read"),
            &bearer,
            format!(r#"{{"through_position":{through_position}}}"#),
        )
        .ok()
        .await;
    assert_eq!(read["read_through_position"], through_position);

    let discussions = app
        .get(format!("{base}/timeline?limit=25"), &bearer)
        .ok()
        .await;
    assert_eq!(discussions["discussions"].as_array().unwrap().len(), 1);
    assert_eq!(
        discussions["discussions"][0]["client_discussion_id"],
        "root-1"
    );
    assert_eq!(
        discussions["discussions"][0]["latest_replies"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let replies = app
        .get(
            format!("{base}/threads/{discussion_id}/replies?limit=50"),
            &bearer,
        )
        .ok()
        .await;
    assert_eq!(replies["replies"].as_array().unwrap().len(), 2);

    let changes = app
        .get(
            format!("{base}/timeline/changes?after=0&limit=100"),
            &bearer,
        )
        .ok()
        .await;
    assert_eq!(changes["discussions"].as_array().unwrap().len(), 1);
    assert_eq!(changes["discussions"][0]["client_discussion_id"], "root-1");
    assert_eq!(changes["has_more"], false);

    let activity = app
        .get(format!("{base}/activity?after=0&limit=100"), &bearer)
        .ok()
        .await;
    let kinds = activity["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        vec![
            "Started",
            "IdentityEdited",
            "DiscussionResolved",
            "DiscussionReopened",
        ]
    );
    let started = &activity["events"][0]["payload"]["Started"];
    assert!(started.get("title").is_none());
    assert!(started.get("description_markdown").is_none());
    assert_eq!(
        started["identity"]["title_sha256"].as_str().unwrap().len(),
        64
    );
    assert_eq!(started["identity"]["description_byte_count"], 0);

    let latest_activity = app
        .get(format!("{base}/activity?latest=true&limit=2"), &bearer)
        .ok()
        .await;
    let kinds = latest_activity["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(kinds, vec!["DiscussionResolved", "DiscussionReopened"]);
}
