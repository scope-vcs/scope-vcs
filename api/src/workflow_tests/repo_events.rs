use super::*;
use crate::after_commit::AfterCommit;
use crate::repo_events::{RepoChangeKind, RepoChangeReason, repository_change_event};
use scope_domain::requests::{RequestActorRole, StartRequestInput};
use scope_domain::views::{ViewId, ZoneId};
use std::time::Duration;
use tokio_stream::StreamExt;

mod reconciliation;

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

async fn events_since(state: AppState, auth: Option<String>, since: u64) -> Response {
    api_request(
        router(state),
        "GET",
        &format!("/v1/repos/owner/repo/events?since={since}"),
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

async fn advance_reconciliation() {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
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
async fn real_git_push_emits_one_post_commit_event_and_failed_push_emits_none() {
    let secret = "scope_git_sse_test";
    let state = test_state_with_git_push_token(secret).await;
    cache_test_jwks(&state);
    let (origin, _server) = spawn_test_server(&state).await;
    let response = events(state.clone(), Some(bearer_header())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );

    let permissioned_remote = format!("{origin}/git/private/{TEST_REPO_ID}").replacen(
        "http://",
        &format!("http://scope:{secret}@"),
        1,
    );
    let public_remote = format!("{origin}/git/public/{TEST_REPO_ID}");
    let source = TempGitRepo(unique_test_path("sse-real-push"));
    run_git(
        None,
        &["clone", &public_remote, source.to_str().unwrap()],
        "clone repository for SSE push",
    )
    .unwrap();
    run_git(
        Some(&source),
        &["remote", "set-url", "origin", &permissioned_remote],
        "point SSE fixture at permissioned remote",
    )
    .unwrap();
    fs::write(source.join("README.html"), "<h1>SSE push</h1>\n").unwrap();
    run_git(
        Some(&source),
        &["add", "README.html"],
        "stage SSE landing file",
    )
    .unwrap();
    commit_all(&source, "add landing file through real push");
    configure_push_intent_header(&state, &source, &permissioned_remote, &test_owner_id()).await;
    run_git(
        Some(&source),
        &["push", "origin", "HEAD:main"],
        "push landing file for SSE event",
    )
    .unwrap();

    let version = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
        .record
        .change_version;
    let event = next_repo_change_event(&mut stream, version).await;
    assert!(event.contains(r#""reason":"push-received""#), "{event}");
    assert!(event.contains(&format!(r#""version":{version}"#)));
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            next_repo_change_event(&mut stream, version)
        )
        .await
        .is_err()
    );

    fs::write(source.join("README.html"), "<h1>stale intent</h1>\n").unwrap();
    run_git(
        Some(&source),
        &["add", "README.html"],
        "stage stale-intent landing file",
    )
    .unwrap();
    commit_all(&source, "prepare stale push intent");
    let header_key = format!("http.{permissioned_remote}.extraHeader");
    run_git(
        Some(&source),
        &["config", "--unset-all", &header_key],
        "clear previous push intent",
    )
    .unwrap();
    configure_push_intent_header(&state, &source, &permissioned_remote, &test_owner_id()).await;
    fs::write(source.join("README.html"), "<h1>different head</h1>\n").unwrap();
    run_git(
        Some(&source),
        &["add", "README.html"],
        "change head after minting push intent",
    )
    .unwrap();
    run_git(
        Some(&source),
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "commit",
            "--amend",
            "--no-edit",
        ],
        "invalidate push intent head",
    )
    .unwrap();
    let failed = run_git_output(
        Some(&source),
        &["push", "origin", "HEAD:main"],
        "reject stale-intent push",
    )
    .unwrap();
    assert!(!failed.status.success());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            next_repo_change_event(&mut stream, version + 1)
        )
        .await
        .is_err()
    );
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
async fn repo_events_stay_private_when_only_canonical_rules_are_public() {
    let state = test_state_with_repo();
    let mut repo = private_repo_with_readme(&state).await;
    repo.repo_config
        .files
        .rules
        .push(scope_domain::repo_config::RepoConfigFileRule {
            path: "/.scope/RULES.md".to_string(),
            zone: ZoneId::parse("public").unwrap(),
        });
    repo.policy
        .add_rule(
            LabelRule {
                path: ScopePath::parse("/.scope/RULES.md").unwrap(),
                zone: ZoneId::parse("public").unwrap(),
            },
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    replace_test_repo(&state, repo).await;

    let response = events(state, None).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn repo_events_stream_permission_changes_to_members() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let writer_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_writer");
    let mut repo = repo_with_readme(&state).await;
    repo.collaboration.members.push(test_repository_member(
        TEST_REPO_ID,
        writer_id.clone(),
        member_permissions(true, false),
    ));
    replace_test_repo(&state, repo).await;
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

    let updated = api_request(
        router(state.clone()),
        "PATCH",
        &format!("/v1/repos/owner/repo/members/{writer_id}"),
        Some(&bearer_header()),
        Some(r#"{"permissions":{"can_push":false,"can_change_file_visibility":false,"view":"private"}}"#),
    )
    .await;
    expect_json(updated, StatusCode::OK).await;
    let repo = state
        .metadata
        .repositories()
        .repository_for_tests(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    let member = repo
        .collaboration
        .members
        .iter()
        .find(|member| member.user_id == writer_id)
        .unwrap();
    assert_eq!(member.permissions, member_permissions(false, false));
    let version = repo.record.change_version;

    let event = next_event(&mut stream).await;
    assert!(event.contains("event: repo-change"), "{event}");
    assert!(
        event.contains(r#""reason":"member-permissions-changed""#),
        "{event}"
    );
    assert!(
        event.contains(&format!(r#""version":{version}"#)),
        "{event}"
    );
}

#[tokio::test]
async fn streams_reuse_cached_access_until_an_access_change_or_reconciliation_revalidates_it() {
    let writer_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_writer");
    let changed = |reason: &str| {
        Some(RepoChangeKind::RepositoryChanged {
            reason: reason.to_string(),
        })
    };
    for (case, revalidation) in [
        ("member removed", changed("member-removed")),
        ("push received", changed("push-received")),
        ("first push applied", changed("first-push-applied")),
        ("request merged", changed("request-merged")),
        ("config applied", changed("config-applied")),
        ("repo deleted", changed("repo-deleted")),
        ("redacted change", changed("repo-changed")),
        ("unknown reason", changed("repository-transferred")),
        ("lagged", Some(RepoChangeKind::Lagged)),
        ("reconciliation", None),
    ] {
        let state = test_state_with_repo();
        cache_test_jwks(&state);
        let without_writer = private_repo_with_readme(&state).await;
        let mut with_writer = without_writer.clone();
        with_writer
            .collaboration
            .members
            .push(test_repository_member(
                TEST_REPO_ID,
                writer_id.clone(),
                member_permissions(true, false),
            ));
        replace_test_repo(&state, with_writer).await;
        let response = events(
            state.clone(),
            Some(bearer_header_for("user_writer", "writer@example.com")),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{case}");
        let mut stream = response.into_body().into_data_stream();
        assert!(
            next_event(&mut stream)
                .await
                .contains(r#""kind":{"Synced""#)
        );

        replace_test_repo(&state, without_writer).await;
        for reason in [
            RepoChangeReason::MetadataUpdated,
            RepoChangeReason::RequestRated,
        ] {
            state.repo_events.publish_event(repository_change_event(
                &test_repo_incarnation(),
                1,
                reason,
            ));
            let event = next_event(&mut stream).await;
            assert!(event.contains(reason.as_str()), "{case}: {event}");
        }

        match revalidation {
            Some(kind) => state
                .repo_events
                .publish_event(scope_api_contract::RepoChangeEvent {
                    repo_id: TEST_REPO_ID.to_string(),
                    incarnation_id: test_repo_incarnation().incarnation_id().to_string(),
                    version: 2,
                    kind,
                }),
            None => advance_reconciliation().await,
        }
        let error = next_application_event(&mut stream).await;
        assert!(error.contains("event: error"), "{case}: {error}");
        assert!(error.contains(r#""code":"not_found""#), "{case}: {error}");
        assert!(stream.next().await.is_none(), "{case}");
    }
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
async fn a_slow_stream_rereads_a_request_deleted_after_a_faster_stream_cached_it() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            },
            id: "req_deleted_draft".to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: "deleted-draft".to_string(),
            author_user_id: test_owner_id(),
            title: Some("Deleted draft".to_string()),
            author_role: RequestActorRole::Owner,
            author_view: ViewId::parse("private").unwrap(),
            view: ViewId::parse("private").unwrap(),
            main_ancestor_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            event_id: "event_deleted_draft_started".to_string(),
            now_unix: 1,
        })
        .await
        .unwrap();
    let mut fast = events(state.clone(), Some(bearer_header()))
        .await
        .into_body()
        .into_data_stream();
    let mut slow = events(state.clone(), Some(bearer_header()))
        .await
        .into_body()
        .into_data_stream();
    for stream in [&mut fast, &mut slow] {
        assert!(next_event(stream).await.contains(r#""kind":{"Synced""#));
    }

    state
        .after_commit_request_state(&test_repo_incarnation(), "req_deleted_draft")
        .await;
    let cached = next_application_event(&mut fast).await;
    assert!(cached.contains("req_deleted_draft"), "{cached}");
    let deleted = api_request(
        router(state.clone()),
        "DELETE",
        "/v1/repos/owner/repo/requests/req_deleted_draft",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);

    let event = next_application_event(&mut slow).await;
    assert!(event.contains(r#""reason":"request-deleted""#), "{event}");
    assert!(!event.contains("req_deleted_draft"), "{event}");
}

#[tokio::test]
async fn repo_events_send_one_public_error_when_repo_is_deleted() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let app = router(state.clone());
    let response = events(state, Some(bearer_header())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert!(
        next_event(&mut stream)
            .await
            .contains(r#""kind":{"Synced""#)
    );

    let deleted = api_request(
        app,
        "DELETE",
        "/v1/repos/owner/repo",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    let error = next_event(&mut stream).await;
    assert!(error.contains("event: error"), "{error}");
    assert!(error.contains(r#""code":"not_found""#), "{error}");
    assert!(error.contains(r#""retryable":false"#), "{error}");
    assert!(
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn event_streams_isolate_missed_recreation_notifications() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let response = events(state.clone(), Some(bearer_header())).await;
    let mut old_stream = response.into_body().into_data_stream();
    let initial = next_event(&mut old_stream).await;
    assert!(initial.contains(r#""incarnation_id":"repoi_workflow_test""#));

    let mut recreated = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    recreated.record.incarnation_id = "repoi_recreated_events".to_string();
    let recreated_incarnation = recreated.incarnation();
    state
        .metadata
        .repositories()
        .recreate_repository_for_tests(recreated)
        .await
        .unwrap();
    state.after_commit([AfterCommit::repo_change(
        &recreated_incarnation,
        1,
        RepoChangeReason::MetadataUpdated,
    )]);

    let error = next_event(&mut old_stream).await;
    assert!(error.contains("event: error"), "{error}");
    assert!(error.contains(r#""code":"conflict""#), "{error}");

    let response = events(state.clone(), Some(bearer_header())).await;
    let mut new_stream = response.into_body().into_data_stream();
    let connected = next_event(&mut new_stream).await;
    assert!(connected.contains(r#""incarnation_id":"repoi_recreated_events""#));
    state.repo_events.publish_event(repository_change_event(
        &test_repo_incarnation(),
        99,
        RepoChangeReason::MetadataUpdated,
    ));
    state.after_commit([AfterCommit::repo_change(
        &recreated_incarnation,
        2,
        RepoChangeReason::MetadataUpdated,
    )]);
    let resync = next_event(&mut new_stream).await;
    assert!(resync.contains(r#""kind":"Lagged""#), "{resync}");
    assert!(resync.contains(r#""incarnation_id":"repoi_recreated_events""#));
    assert!(!resync.contains(r#""version":99"#));
    let update = next_event(&mut new_stream).await;
    assert!(update.contains("event: repo-change"), "{update}");
    assert!(update.contains(r#""version":2"#), "{update}");
    assert!(update.contains(r#""incarnation_id":"repoi_recreated_events""#));
    assert!(!update.contains(r#""version":99"#));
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

#[tokio::test]
async fn run_and_dependency_changes_reach_members_but_not_public_repo_streams() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let public = events(state.clone(), None).await;
    let member = events(state.clone(), Some(bearer_header())).await;
    assert_eq!(public.status(), StatusCode::OK);
    assert_eq!(member.status(), StatusCode::OK);
    let mut public_stream = public.into_body().into_data_stream();
    let mut member_stream = member.into_body().into_data_stream();
    assert!(next_event(&mut public_stream).await.contains("Synced"));
    assert!(next_event(&mut member_stream).await.contains("Synced"));

    for (kind, member_sees) in [
        (
            scope_api_contract::RepoChangeKind::DependenciesChanged,
            "DependenciesChanged",
        ),
        (
            scope_api_contract::RepoChangeKind::GitHubWorkflowRunsChanged,
            "GitHubWorkflowRunsChanged",
        ),
        (
            scope_api_contract::RepoChangeKind::GitHubWorkflowRunChanged { github_run_id: 42 },
            r#""github_run_id":42"#,
        ),
    ] {
        state
            .repo_events
            .publish_event(scope_api_contract::RepoChangeEvent {
                repo_id: TEST_REPO_ID.to_string(),
                incarnation_id: test_repo_incarnation().incarnation_id().to_string(),
                version: 0,
                kind,
            });
        let member_event = next_event(&mut member_stream).await;
        assert!(member_event.contains(member_sees), "{member_event}");
        assert!(
            tokio::time::timeout(Duration::from_millis(250), public_stream.next())
                .await
                .is_err(),
            "public stream received {member_sees}"
        );
    }
}

#[tokio::test]
async fn event_streams_end_when_shutdown_begins_so_connections_can_drain() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let response = events(state.clone(), Some(bearer_header())).await;
    let mut open = response.into_body().into_data_stream();
    assert!(next_event(&mut open).await.contains(r#""kind":{"Synced""#));

    state.end_event_streams();

    let ended = tokio::time::timeout(Duration::from_secs(2), open.next())
        .await
        .expect("the open stream must end without waiting for a keep-alive");
    assert!(ended.is_none());
    let late = events(state, Some(bearer_header())).await;
    let mut late = late.into_body().into_data_stream();
    next_event(&mut late).await;
    assert!(late.next().await.is_none());
}
