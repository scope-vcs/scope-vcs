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
    let started = api_request(
        app.clone(),
        "POST",
        "/v1/repos/owner/repo/requests",
        Some(&bearer),
        Some(r#"{"name":"fix-parser-crash","view":"public"}"#),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    let started = response_json(started).await;
    let request_id = started["request"]["id"].as_str().unwrap();
    let base = format!("/v1/repos/owner/repo/requests/{request_id}");

    let anonymous_create = api_request(
        app.clone(),
        "POST",
        &format!("{base}/timeline"),
        None,
        Some(r#"{"body_markdown":"No auth","client_discussion_id":"anonymous"}"#),
    )
    .await;
    assert_eq!(anonymous_create.status(), StatusCode::UNAUTHORIZED);

    let identity = api_request(app.clone(), "PATCH", &base, Some(&bearer), Some(r###"{"title":"Fix parser ownership","description_markdown":"## Intent\nFix parser ownership."}"###))
    .await;
    assert_eq!(identity.status(), StatusCode::OK);
    let identity = response_json(identity).await;
    assert_eq!(identity["request"]["title"], "Fix parser ownership");
    assert_eq!(
        identity["request"]["description_markdown"],
        "## Intent\nFix parser ownership."
    );

    let empty_edit = api_request(app.clone(), "PATCH", &base, Some(&bearer), Some("{}")).await;
    assert_eq!(empty_edit.status(), StatusCode::BAD_REQUEST);

    let unchanged_edit = api_request(
        app.clone(),
        "PATCH",
        &base,
        Some(&bearer),
        Some(r###"{"title":"Fix parser ownership"}"###),
    )
    .await;
    assert_eq!(unchanged_edit.status(), StatusCode::CONFLICT);

    let events = api_request(
        app.clone(),
        "GET",
        "/v1/repos/owner/repo/events",
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(events.status(), StatusCode::OK);
    let mut event_stream = events.into_body().into_data_stream();
    let connected = event_stream.next().await.unwrap().unwrap();
    assert!(
        String::from_utf8(connected.to_vec())
            .unwrap()
            .contains("Synced")
    );

    let created = api_request(
        app.clone(),
        "POST",
        &format!("{base}/timeline"),
        Some(&bearer),
        Some(r#"{"body_markdown":"Who owns parser recovery?","client_discussion_id":"root-1"}"#),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK);
    let created = response_json(created).await;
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

    let retried = api_request(
        app.clone(),
        "POST",
        &format!("{base}/timeline"),
        Some(&bearer),
        Some(r#"{"body_markdown":"Who owns parser recovery?","client_discussion_id":"root-1"}"#),
    )
    .await;
    assert_eq!(retried.status(), StatusCode::OK);
    let retried = response_json(retried).await;
    assert_eq!(retried["discussion"]["id"], discussion_id);
    assert_eq!(
        recording
            .event_names()
            .into_iter()
            .filter(|name| *name == "discussion:discussion_create")
            .count(),
        1
    );

    let reply = api_request(
        app.clone(),
        "POST",
        &format!("{base}/threads/{discussion_id}/replies"),
        Some(&bearer),
        Some(r#"{"body_markdown":"The parser module should own it.","client_reply_id":"reply-1","reply_to_reply_id":null,"wait_after_reply":false}"#),
    )
    .await;
    assert_eq!(reply.status(), StatusCode::OK);
    let reply = response_json(reply).await;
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

    let retried_reply = api_request(
        app.clone(),
        "POST",
        &format!("{base}/threads/{discussion_id}/replies"),
        Some(&bearer),
        Some(r#"{"body_markdown":"The parser module should own it.","client_reply_id":"reply-1","reply_to_reply_id":null,"wait_after_reply":false}"#),
    )
    .await;
    assert_eq!(retried_reply.status(), StatusCode::OK);
    assert_eq!(
        recording
            .event_names()
            .into_iter()
            .filter(|name| *name == "discussion:reply_create")
            .count(),
        1
    );

    let exact_reply = api_request(
        app.clone(),
        "GET",
        &format!("{base}/threads/{discussion_id}/replies?reply={first_reply_id}"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(exact_reply.status(), StatusCode::OK);
    let exact_reply = response_json(exact_reply).await;
    assert_eq!(exact_reply["next_before_position"], serde_json::Value::Null);
    assert_eq!(exact_reply["replies"].as_array().unwrap().len(), 1);
    assert_eq!(exact_reply["replies"][0]["id"], first_reply_id);

    let missing_reply = api_request(
        app.clone(),
        "GET",
        &format!("{base}/threads/{discussion_id}/replies?reply=missing"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(missing_reply.status(), StatusCode::OK);
    let missing_reply = response_json(missing_reply).await;
    assert_eq!(missing_reply["replies"].as_array().unwrap().len(), 0);

    let resolved = api_request(
        app.clone(),
        "POST",
        &format!("{base}/threads/{discussion_id}/resolve"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let resolved = response_json(resolved).await;
    assert_eq!(resolved["discussion"]["status"], "Resolved");
    assert_eq!(resolved["discussion"]["unread_count"], 0);

    let rejected_reply = api_request(
        app.clone(),
        "POST",
        &format!("{base}/threads/{discussion_id}/replies"),
        Some(&bearer),
        Some(r#"{"body_markdown":"One more point.","client_reply_id":"reply-rejected","reply_to_reply_id":null,"wait_after_reply":false}"#),
    )
    .await;
    assert_eq!(rejected_reply.status(), StatusCode::CONFLICT);

    let reopened = api_request(
        app.clone(),
        "POST",
        &format!("{base}/threads/{discussion_id}/reopen-and-reply"),
        Some(&bearer),
        Some(&format!(
            r#"{{"body_markdown":"One more point.","client_reply_id":"reply-2","reply_to_reply_id":"{first_reply_id}","wait_after_reply":false}}"#
        )),
    )
    .await;
    assert_eq!(reopened.status(), StatusCode::OK);
    let reopened = response_json(reopened).await;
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

    let read = api_request(
        app.clone(),
        "PUT",
        &format!("{base}/threads/{discussion_id}/read"),
        Some(&bearer),
        Some(&format!(r#"{{"through_position":{through_position}}}"#)),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(
        response_json(read).await["read_through_position"],
        through_position
    );

    let discussions = api_request(
        app.clone(),
        "GET",
        &format!("{base}/timeline?limit=25"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(discussions.status(), StatusCode::OK);
    let discussions = response_json(discussions).await;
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

    let replies = api_request(
        app.clone(),
        "GET",
        &format!("{base}/threads/{discussion_id}/replies?limit=50"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(replies.status(), StatusCode::OK);
    assert_eq!(
        response_json(replies).await["replies"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let changes = api_request(
        app.clone(),
        "GET",
        &format!("{base}/timeline/changes?after=0&limit=100"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(changes.status(), StatusCode::OK);
    let changes = response_json(changes).await;
    assert_eq!(changes["discussions"].as_array().unwrap().len(), 1);
    assert_eq!(changes["discussions"][0]["client_discussion_id"], "root-1");
    assert_eq!(changes["has_more"], false);

    let activity = api_request(
        app.clone(),
        "GET",
        &format!("{base}/activity?after=0&limit=100"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(activity.status(), StatusCode::OK);
    let activity = response_json(activity).await;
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

    let latest_activity = api_request(
        app,
        "GET",
        &format!("{base}/activity?latest=true&limit=2"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(latest_activity.status(), StatusCode::OK);
    let latest_activity = response_json(latest_activity).await;
    let kinds = latest_activity["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(kinds, vec!["DiscussionResolved", "DiscussionReopened"]);
}
