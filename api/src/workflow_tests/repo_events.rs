use super::*;
use crate::after_commit::AfterCommit;
use crate::repo_events::{RepoChangeReason, repository_change_event};
use scope_domain::requests::{RequestActorRole, StartRequestInput};
use scope_domain::views::ViewId;
use std::time::Duration;
use tokio_stream::StreamExt;

async fn events(state: AppState, auth: Option<String>) -> Response {
    api_request(
        router(state),
        "GET",
        "/v1/repos/owner/repo/events",
        auth.as_deref(),
        None,
    )
    .await
}

async fn next_event(stream: &mut axum::body::BodyDataStream) -> String {
    let bytes = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn next_repo_change_event(
    stream: &mut axum::body::BodyDataStream,
    expected_version: u64,
) -> String {
    let expected_version = format!(r#""version":{expected_version}"#);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let bytes = stream.next().await.unwrap().unwrap();
            let event = String::from_utf8(bytes.to_vec()).unwrap();
            if event.contains("event: repo-change") && event.contains(&expected_version) {
                return event;
            }
        }
    })
    .await
    .unwrap()
}

async fn next_application_event(stream: &mut axum::body::BodyDataStream) -> String {
    loop {
        let event = next_event(stream).await;
        if !event.starts_with(':') {
            return event;
        }
    }
}

async fn private_repo_with_readme(state: &AppState) -> Repository {
    set_test_default_zone(state, "private").await;
    repo_with_readme(state).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_push_emits_one_post_commit_event_and_a_refused_push_emits_none() {
    use super::native_vcs::{native, owner, upload, upsert};
    let native = native().await;
    let response = events(native.state.clone(), Some(bearer_header())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );

    let stale_ops = [upsert("/README.html", b"<h1>stale</h1>\n")];
    let stale = native.prepare("private", &owner(), &stale_ops).await;
    let landing = b"<h1>native push</h1>\n";
    native
        .push(
            "private",
            &owner(),
            &[upsert("/README.html", landing)],
            vec![upload(landing)],
        )
        .await;
    let version = find_repo(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
        .record
        .change_version;
    let event = next_repo_change_event(&mut stream, version).await;
    assert!(event.contains(r#""reason":"push-received""#), "{event}");
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            next_repo_change_event(&mut stream, version)
        )
        .await
        .is_err()
    );

    let (status, _) = native
        .apply_raw(
            "private",
            &owner(),
            stale.ticket_id,
            &stale_ops,
            vec![upload(b"<h1>stale</h1>\n")],
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        find_repo(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .unwrap()
            .record
            .change_version,
        version
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            next_repo_change_event(&mut stream, version + 1)
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn an_access_change_withholds_events_buffered_before_it_from_a_removed_member() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let writer_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_writer");
    let without_writer = private_repo_with_readme(&state).await;
    let mut with_writer = without_writer.clone();
    with_writer
        .collaboration
        .members
        .push(test_repository_member(
            TEST_REPO_ID,
            writer_id,
            member_permissions(true, false),
        ));
    replace_test_repo(&state, with_writer).await;
    let response = events(
        state.clone(),
        Some(bearer_header_for("user_writer", "writer@example.com")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );

    state.repo_events.publish_event(repository_change_event(
        &test_repo_incarnation(),
        1,
        RepoChangeReason::MetadataUpdated,
    ));
    replace_test_repo(&state, without_writer).await;
    state.repo_events.publish_event(repository_change_event(
        &test_repo_incarnation(),
        2,
        RepoChangeReason::MemberRemoved,
    ));

    let error = next_application_event(&mut stream).await;
    assert!(error.contains("event: error"), "{error}");
    assert!(error.contains(r#""code":"not_found""#), "{error}");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn public_repo_stream_drops_private_request_identifiers() {
    let state = test_state_with_readme().await;
    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()).clone(),
            },
            id: "req_private_stream".to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: "private-stream".to_string(),
            author_user_id: test_owner_id(),
            title: Some("Private stream".to_string()),
            author_role: RequestActorRole::Owner,
            author_view: scope_domain::views::ViewId::parse("private").unwrap(),
            view: ViewId::parse("private").unwrap(),
            main_ancestor_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            event_id: "event_private_stream_started".to_string(),
            now_unix: 1,
        })
        .await
        .unwrap();
    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()).clone(),
            },
            id: "req_public_stream".to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: "public-stream".to_string(),
            author_user_id: test_owner_id(),
            title: Some("Public stream".to_string()),
            author_role: RequestActorRole::Owner,
            author_view: scope_domain::views::ViewId::parse("private").unwrap(),
            view: ViewId::parse("public").unwrap(),
            main_ancestor_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            event_id: "event_public_stream_started".to_string(),
            now_unix: 1,
        })
        .await
        .unwrap();
    state
        .metadata
        .requests()
        .mutate_request_for_tests("req_public_stream", |request| {
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(2),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = 2;
        })
        .await
        .unwrap();

    let response = events(state.clone(), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );

    state
        .after_commit_request_state(&test_repo_incarnation(), "req_private_stream")
        .await;
    state.after_commit([AfterCommit::request_timeline(
        &test_repo_incarnation(),
        "req_private_stream".to_string(),
        "discussion_private".to_string(),
        2,
        ViewId::parse("private").unwrap(),
    )]);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(250), stream.next())
            .await
            .is_err()
    );

    state
        .after_commit_request_state(&test_repo_incarnation(), "req_public_stream")
        .await;
    let state_changed = next_event(&mut stream).await;
    assert!(state_changed.contains(r#""RequestStateChanged":{"request_id":"req_public_stream""#));
    assert!(state_changed.contains("req_public_stream"));
    assert!(!state_changed.contains("req_private_stream"));

    state.after_commit([AfterCommit::request_timeline(
        &test_repo_incarnation(),
        "req_public_stream".to_string(),
        "discussion_ready".to_string(),
        2,
        ViewId::parse("public").unwrap(),
    )]);
    let ready = next_event(&mut stream).await;
    assert!(ready.contains("discussion_ready"));

    state.after_commit([AfterCommit::request_timeline(
        &test_repo_incarnation(),
        "req_public_stream".to_string(),
        "discussion_open".to_string(),
        3,
        ViewId::parse("public").unwrap(),
    )]);
    let visible = next_event(&mut stream).await;
    assert!(visible.contains("req_public_stream"));
    assert!(visible.contains("discussion_open"));
    assert!(!visible.contains("req_private_stream"));
}
