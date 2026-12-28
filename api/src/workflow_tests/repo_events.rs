use super::request_auto_merge::{SECOND_HEAD, auto_merge_route, open_request_with_revision};
use super::*;
use crate::after_commit::AfterCommit;
use crate::repo_events::{RepoChangeReason, repository_change_event};
use scope_domain::requests::{RequestActorRole, StartRequestInput};
use scope_domain::views::ViewId;
use std::time::Duration;
use tokio_stream::StreamExt;

pub(super) async fn subscribe(
    state: &AppState,
    bearer: Option<&str>,
) -> axum::body::BodyDataStream {
    let response = state
        .get("/v1/repos/owner/repo/events", bearer)
        .expect_status(StatusCode::OK)
        .await;
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );
    stream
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

pub(super) async fn next_application_event(stream: &mut axum::body::BodyDataStream) -> String {
    loop {
        let event = next_event(stream).await;
        if !event.starts_with(':') {
            return event;
        }
    }
}

pub(super) async fn events_before_home_update(
    stream: &mut axum::body::BodyDataStream,
) -> Vec<String> {
    let mut events = Vec::new();
    loop {
        let event = next_application_event(stream).await;
        if event.contains("home-updated") {
            return events;
        }
        events.push(event);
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
    let mut stream = subscribe(&native.state, Some(&bearer_header())).await;

    let stale_ops = [upsert("/README.html", b"<h1>stale</h1>\n")];
    let stale = native.prepare("private", &owner(), &stale_ops).await;
    let landing = b"<h1>native push</h1>\n";
    native
        .push_files("private", &owner(), &[("/README.html", landing)])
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
    let writer = bearer_header_for("user_writer", "writer@example.com");
    let mut stream = subscribe(&state, Some(&writer)).await;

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
    for (id, name, title, view, event_id) in [
        (
            "req_private_stream",
            "private-stream",
            "Private stream",
            "private",
            "event_private_stream_started",
        ),
        (
            "req_public_stream",
            "public-stream",
            "Public stream",
            "public",
            "event_public_stream_started",
        ),
    ] {
        state
            .metadata
            .requests()
            .start_request(StartRequestInput {
                base: scope_domain::requests::RequestBase::Main {
                    review_base_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                },
                id: id.to_string(),
                repo_id: TEST_REPO_ID.to_string(),
                name: name.to_string(),
                author_user_id: test_owner_id(),
                title: Some(title.to_string()),
                description_markdown: None,
                author_role: RequestActorRole::Owner,
                author_view: ViewId::parse("private").unwrap(),
                view: ViewId::parse(view).unwrap(),
                main_ancestor_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                event_id: event_id.to_string(),
                now_unix: 1,
            })
            .await
            .unwrap();
    }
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

    let mut stream = subscribe(&state, None).await;

    state
        .after_commit_request_state(&test_repo_incarnation(), "req_private_stream")
        .await;
    state.after_commit([AfterCommit::request_timeline(
        &test_repo_incarnation(),
        "req_private_stream".to_string(),
        "discussion_private".to_string(),
        2,
        view("private"),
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
        view("public"),
    )]);
    let ready = next_event(&mut stream).await;
    assert!(ready.contains("discussion_ready"));

    state.after_commit([AfterCommit::request_timeline(
        &test_repo_incarnation(),
        "req_public_stream".to_string(),
        "discussion_open".to_string(),
        3,
        view("public"),
    )]);
    let visible = next_event(&mut stream).await;
    assert!(visible.contains("req_public_stream"));
    assert!(visible.contains("discussion_open"));
    assert!(!visible.contains("req_private_stream"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_visitors_read_survives_an_invite_they_never_hear_about_but_not_a_push() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let member = ("user_member", "member", "member@example.com");
    add_test_member(&state, member, member_permissions(true, false)).await;
    let member_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_member");
    let repositories = state.metadata.repositories();
    let opened = async |viewer| {
        let read = repositories.repository_read_access(TEST_REPO_OWNER, TEST_REPO_NAME, viewer);
        let repo = read.await.unwrap().unwrap();
        let main = repositories.repository_main_oid(&repo).await.unwrap();
        (repo, main)
    };
    let visitor = opened(None).await;
    let member = opened(Some(member_id.as_str())).await;
    let continues = async |(repo, main): &(_, Option<String>)| {
        let main_oid = repositories.repository_main_oid(repo).await;
        let checked = repositories
            .main_to_check_against(repo, main.as_deref())
            .await;
        [main_oid.is_ok(), checked.is_ok()]
    };
    assert_eq!(continues(&visitor).await, [true; 2]);
    assert_eq!(continues(&member).await, [true; 2]);

    let invite = serde_json::json!({
        "email": "invitee@example.com",
        "permissions": member_permissions(true, false),
    });
    state
        .post("/v1/repos/owner/repo/invites", &bearer_header(), invite)
        .ok()
        .await;
    assert_eq!(continues(&visitor).await, [true; 2]);
    assert_eq!(continues(&member).await, [false; 2]);

    seed_main(&state, "second", &[("/README.md", "changed")]).await;
    assert_eq!(continues(&visitor).await, [false; 2]);
}

struct Visitor {
    bearer: Option<String>,
    stream: axum::body::BodyDataStream,
    page: String,
}

impl Visitor {
    async fn arrive(state: &AppState, bearer: Option<String>) -> Self {
        Self {
            stream: subscribe(state, bearer.as_deref()).await,
            page: page(state, bearer.as_deref()).await,
            bearer,
        }
    }

    async fn hears(&mut self, state: &AppState, change: &str) -> bool {
        let heard = events_before_home_update(&mut self.stream).await;
        let page = page(state, self.bearer.as_deref()).await;
        assert!(
            page == self.page || !heard.is_empty(),
            "{change} went unnoticed"
        );
        self.page = page;
        !heard.is_empty()
    }
}

async fn page(state: &AppState, bearer: Option<&str>) -> String {
    let mut page = String::new();
    for path in [
        String::new(),
        "/requests".to_string(),
        "/requests/queue/bootstrap".to_string(),
        "/requests/req_open/state".to_string(),
        "/requests/req_open/auto-merge".to_string(),
        "/requests/req_open/timeline".to_string(),
        "/history".to_string(),
        "/files".to_string(),
    ] {
        let read = state.get(format!("/v1/repos/owner/repo{path}"), bearer);
        page += &read.ok().await.to_string();
    }
    page
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn visitors_hear_of_every_change_to_their_page_and_of_no_private_one() {
    let (state, revision) =
        open_request_with_revision("req_open", test_owner_id(), view("public")).await;
    let owner = bearer_header();
    let member_subject = ("user_member", "member", "member@example.com");
    let member = add_test_member(&state, member_subject, member_permissions(true, false)).await;
    let member_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_member");
    let reader = bearer_header_for("user_reader", "reader@example.com");
    let mut visitors = [
        Visitor::arrive(&state, None).await,
        Visitor::arrive(&state, Some(reader.clone())).await,
    ];

    let repo = "/v1/repos/owner/repo";
    let open = &format!("{repo}/requests/req_open");
    let permissions = |view: &str| serde_json::json!({"view": view, "can_push": true, "can_change_file_visibility": false});
    let demotion = serde_json::json!({ "permissions": permissions("public") });
    let promotion = serde_json::json!({ "permissions": permissions("private") });
    let member_route = &format!("{repo}/members/{member_id}");
    let secret = std::cell::RefCell::new(String::new());
    let invite = std::cell::RefCell::new(String::new());
    let title = |title: &str| serde_json::json!({ "title": title });

    for (change, expected) in [
        ("private request started", [false; 2]),
        ("private request edited", [false; 2]),
        ("private request deleted", [false; 2]),
        ("public request edited", [true; 2]),
        ("member demoted", [false; 2]),
        ("member promoted", [false; 2]),
        ("auto-merge enabled", [true; 2]),
        ("member with auto-merge demoted", [true; 2]),
        ("invite created", [false; 2]),
        ("invite accepted", [false, true]),
        ("member removed", [true; 2]),
    ] {
        let secret_route = format!("{repo}/requests/{}", secret.borrow());
        match change {
            "private request started" => {
                *secret.borrow_mut() =
                    super::requests::start_private_request(&state, "secret", None).await;
            }
            "private request edited" => {
                state
                    .patch(secret_route, &owner, title("Hidden plan"))
                    .ok()
                    .await;
            }
            "private request deleted" => {
                state.delete(secret_route, &owner).ok().await;
            }
            "public request edited" => {
                state.patch(open, &owner, title("Open plan")).ok().await;
            }
            "member demoted" | "member with auto-merge demoted" => {
                state.patch(member_route, &owner, &demotion).ok().await;
            }
            "member promoted" => {
                state.patch(member_route, &owner, &promotion).ok().await;
            }
            "auto-merge enabled" => {
                let head = serde_json::json!({"expected_revision_id": revision, "expected_head_oid": SECOND_HEAD});
                state
                    .post(auto_merge_route("req_open"), &member, head)
                    .ok()
                    .await;
            }
            "invite created" => {
                let body = serde_json::json!({"email": "reader@example.com", "permissions": permissions("private")});
                let created = state
                    .post(format!("{repo}/invites"), &owner, body)
                    .ok()
                    .await;
                *invite.borrow_mut() = created["id"].as_str().unwrap().to_string();
            }
            "invite accepted" => {
                let links = format!("{repo}/invites/{}/links", invite.borrow());
                let link = state.post(links, &owner, None).ok().await;
                let token = link["invite_url"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_string();
                state
                    .post(
                        format!("/v1/repository-invites/{token}/accept"),
                        &reader,
                        None,
                    )
                    .ok()
                    .await;
            }
            "member removed" => {
                state.delete(member_route, &owner).ok().await;
            }
            other => panic!("{other}"),
        }
        state.after_commit([AfterCommit::home_invalidated(
            &test_repo_incarnation(),
            None,
        )]);
        for (visitor, expected) in visitors.iter_mut().zip(expected) {
            let signed_in = visitor.bearer.is_some();
            assert_eq!(
                visitor.hears(&state, change).await,
                expected,
                "{change}, signed in: {signed_in}"
            );
        }
    }
}

#[tokio::test]
async fn home_and_theme_changes_refresh_only_the_intended_readers_after_commit() {
    for (resource, field, value) in [
        ("home", "html", "<p>Work</p>"),
        ("theme", "theme", r#"{"name":"Work"}"#),
    ] {
        check_personal_invalidation(resource, field, value).await;
    }
}

async fn check_personal_invalidation(resource: &str, field: &str, value: &str) {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let owner = bearer_header();
    let reader = bearer_header_for("user_reader", "reader@example.com");
    let mut author = subscribe(&state, Some(&reader)).await;
    let mut maintainer = subscribe(&state, Some(&owner)).await;
    let mut visitor = subscribe(&state, None).await;
    let app = router(state.clone());
    let personal = &format!("/v1/repos/owner/repo/{resource}/personal");
    let shared = &format!("/v1/repos/owner/repo/{resource}/repository");
    let layout = serde_json::json!({"expected_version": 0, (field): value});
    let clear = serde_json::json!({"expected_version": 1, (field): null});

    app.put(personal, &reader, &layout).ok().await;
    app.put(personal, &reader, &layout)
        .expect_status(StatusCode::CONFLICT)
        .await;
    app.put(personal, &reader, &clear).ok().await;
    app.put(shared, &owner, &layout).ok().await;
    app.put(shared, &owner, &clear).ok().await;
    state.repo_events.publish_event(repository_change_event(
        &test_repo_incarnation(),
        1,
        RepoChangeReason::MetadataUpdated,
    ));

    for (stream, count) in [(&mut author, 4), (&mut maintainer, 2), (&mut visitor, 2)] {
        for index in 0..count {
            let event = next_application_event(stream).await;
            let resource = if resource == "theme" && count == 4 && index < 2 {
                "personal-theme"
            } else {
                resource
            };
            assert!(
                event.contains(&format!(r#""reason":"{resource}-updated""#))
                    && !event.contains("personal_user_id"),
                "{event}"
            );
        }
        let marker = next_application_event(stream).await;
        assert!(
            marker.contains("metadata-updated") || marker.contains("repo-changed"),
            "{marker}"
        );
    }
}
