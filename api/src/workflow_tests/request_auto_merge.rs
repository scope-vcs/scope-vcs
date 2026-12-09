use super::native_vcs::{Native, native, owner, upload, upsert, zone};
use super::*;
use scope_domain::requests::SubmitRequestInput;
use scope_domain::requests::{
    RecordRequestRevisionInput, RequestActorRole, RequestRevisionGitFacts, StartRequestInput,
};
use scope_domain::views::ViewId;

const AUTO_REQUEST_ID: &str = "req_auto_merge";
const AUTO_REQUEST_NAME: &str = "auto-merge";
const SECOND_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const THIRD_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const PUBLIC_AUTO_SUBJECT: &str = "user_auto_merge_public";
const PUBLIC_AUTO_EMAIL: &str = "auto-merge-public@example.com";

fn auto_merge_route(request_id: &str) -> String {
    scope_api_contract::routes::repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, request_id)
}

async fn open_request_with_revision(
    request_id: &str,
    author_user_id: String,
    author_role: RequestActorRole,
    view: ViewId,
) -> (AppState, String) {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    if author_user_id != test_owner_id() {
        state
            .metadata
            .auth()
            .insert_user_for_tests(test_user(
                &author_user_id,
                "auto-merge-public",
                PUBLIC_AUTO_EMAIL,
            ))
            .await
            .unwrap();
    }
    let repo = find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let main_oid = crate::vcs::seed::main_base(&state, &repo, &view)
        .await
        .unwrap()
        .main_oid;
    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: main_oid.clone(),
            },
            id: request_id.to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: request_id.replace('_', "-"),
            author_user_id: author_user_id.clone(),
            title: Some("Auto merge request".to_string()),
            author_role,
            author_view: scope_domain::views::ViewId::parse("private").unwrap(),
            view,
            main_ancestor_oid: main_oid,
            event_id: format!("event_{request_id}_started"),
            now_unix: 2,
        })
        .await
        .unwrap();
    let revision_id =
        record_revision(&state, request_id, &author_user_id, None, SECOND_HEAD, 1, 3).await;
    crate::use_cases::request_submit::persist_submission(
        &state.metadata.requests(),
        SubmitRequestInput {
            request_id: request_id.to_string(),
            actor_user_id: author_user_id,
            event_id: format!("event_{request_id}_submitted"),
            now_unix: 4,
        },
    )
    .await
    .unwrap();
    (state, revision_id)
}

async fn open_owner_request(request_id: &str) -> (AppState, String) {
    open_request_with_revision(
        request_id,
        test_owner_id(),
        RequestActorRole::Owner,
        ViewId::parse("private").unwrap(),
    )
    .await
}

async fn record_revision(
    state: &AppState,
    request_id: &str,
    actor_user_id: &str,
    expected_old_head_oid: Option<&str>,
    new_head_oid: &str,
    position: u8,
    now_unix: u64,
) -> String {
    let event_id = format!("event_{request_id}_revision_{position}");
    state
        .metadata
        .requests()
        .record_request_revision(RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: request_id.to_string(),
            actor_user_id: actor_user_id.to_string(),
            expected_old_head_oid: expected_old_head_oid.map(str::to_string),
            new_head_oid: new_head_oid.to_string(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: event_id.clone(),
            body: None,
            now_unix,
        })
        .await
        .unwrap();
    event_id
}

async fn auto_merge_json(
    app: axum::Router,
    method: &str,
    request_id: &str,
    body: Option<&str>,
    expected: StatusCode,
) -> serde_json::Value {
    let bearer = bearer_header();
    expect_json(
        api_request(
            app,
            method,
            &auto_merge_route(request_id),
            Some(&bearer),
            body,
        )
        .await,
        expected,
    )
    .await
}

async fn authorize(
    app: axum::Router,
    request_id: &str,
    revision_id: &str,
    head_oid: &str,
) -> serde_json::Value {
    auto_merge_json(
        app,
        "POST",
        request_id,
        Some(
            &serde_json::json!({
                "expected_revision_id": revision_id,
                "expected_head_oid": head_oid,
            })
            .to_string(),
        ),
        StatusCode::OK,
    )
    .await
}

async fn current_authorization(
    app: axum::Router,
    request_id: &str,
    head_oid: &str,
) -> (serde_json::Value, serde_json::Value) {
    let ready = auto_merge_json(app.clone(), "GET", request_id, None, StatusCode::OK).await;
    let revision_id = ready["revision_id"].as_str().unwrap();
    let active = authorize(app, request_id, revision_id, head_oid).await;
    (ready, active)
}

async fn reconcile(state: &AppState, now_unix: u64) -> usize {
    crate::use_cases::request_auto_merge::reconcile_once(state, now_unix)
        .await
        .unwrap()
}

fn assert_stopped(response: &serde_json::Value, reason: &str) {
    assert_eq!(response["intent"]["status"], "Stopped");
    assert_eq!(response["intent"]["reason"], reason);
}

fn recorded_stop_reasons(
    recording: &scope_product_analytics::RecordingProductAnalytics,
) -> Vec<serde_json::Value> {
    recording
        .event_names()
        .iter()
        .enumerate()
        .filter(|(_, name)| **name == "request:auto_merge_stop")
        .map(|(index, _)| recording.property(index, "stop_reason").unwrap())
        .collect()
}

fn push_head(repo: &FsPath, remote: &str, branch: &str, label: &str) {
    run_git(
        Some(repo),
        &["push", remote, &format!("HEAD:refs/heads/{branch}")],
        label,
    )
    .unwrap();
}

struct NativeAutoMerge {
    native: Native,
    request_id: String,
    head: String,
}

async fn native_request(view: &str) -> NativeAutoMerge {
    let native = native().await;
    native.seed_main().await;
    let bearer = owner();
    let request_id = native
        .start_request_id(&bearer, AUTO_REQUEST_NAME, view)
        .await;
    let revised = native
        .revise_files(
            (view, &bearer),
            &request_id,
            &[("/auto-merge.txt", b"merge this head\n")],
        )
        .await;
    native.submit(&bearer, &request_id).await;
    native.state.check_refreshes.settled().await;
    NativeAutoMerge {
        native,
        request_id,
        head: revised.head_oid,
    }
}

impl NativeAutoMerge {
    fn record(&mut self) -> scope_product_analytics::RecordingProductAnalytics {
        let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
        self.native.state.product_analytics = analytics;
        self.native.app = router(self.native.state.clone());
        recording
    }

    fn app(&self) -> axum::Router {
        self.native.app.clone()
    }

    async fn main_seqs(&self) -> BTreeMap<ZoneId, u64> {
        self.native.sync("private", &owner(), false).await.frontier
    }
}

async fn pushed_git_request(
    label: &str,
    view: ViewId,
) -> (AppState, TempGitRepo, String, String, String, TestServer) {
    let (state, source, _main_head) =
        super::push_intent_completion::published_git_fixture(label).await;
    let app = router(state.clone());
    let bearer = bearer_header();
    let started = expect_json(
        api_request(
            app.clone(),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests"),
            Some(&bearer),
            Some(
                &serde_json::json!({
                    "name": AUTO_REQUEST_NAME,
                    "view": view,
                })
                .to_string(),
            ),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let request_id = started["request"]["id"].as_str().unwrap().to_string();
    let (origin, server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    let public_request_source = if view == ViewId::parse("public").unwrap() {
        let request_source = TempGitRepo(unique_test_path(&format!("{label}-public-request")));
        let public_remote = format!("{origin}/git/public/{TEST_REPO_ID}");
        run_git(
            None,
            &["clone", &public_remote, request_source.to_str().unwrap()],
            "clone public main for auto merge request",
        )
        .unwrap();
        Some(request_source)
    } else {
        None
    };
    let request_source = public_request_source.as_deref().unwrap_or(source.as_ref());
    configure_bearer_header(request_source, &remote, &bearer);
    commit_file(request_source, "auto-merge.txt", "merge this head\n");
    push_head(
        request_source,
        &remote,
        AUTO_REQUEST_NAME,
        "push auto merge request",
    );
    let request_head = git_head_oid(request_source);
    submit_request(app, &request_id, &bearer).await;
    (state, source, remote, request_id, request_head, server)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorization_is_bound_to_the_exact_revision_and_only_the_current_intent_cancels() {
    let (mut state, revision_id) = open_owner_request(AUTO_REQUEST_ID).await;
    let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
    state.product_analytics = analytics;
    let app = router(state.clone());
    let bearer = bearer_header();

    let initial = auto_merge_json(app.clone(), "GET", AUTO_REQUEST_ID, None, StatusCode::OK).await;
    assert_eq!(initial["revision_id"], revision_id);
    assert_eq!(initial["head_oid"], SECOND_HEAD);
    assert!(initial["intent"].is_null());
    assert_eq!(initial["can_enable"], true);

    for body in [
        serde_json::json!({
            "expected_revision_id": "a-different-revision",
            "expected_head_oid": SECOND_HEAD,
        }),
        serde_json::json!({
            "expected_revision_id": revision_id,
            "expected_head_oid": THIRD_HEAD,
        }),
    ] {
        let stale = api_request(
            app.clone(),
            "POST",
            &auto_merge_route(AUTO_REQUEST_ID),
            Some(&bearer),
            Some(&body.to_string()),
        )
        .await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
    }

    let authorized = authorize(app.clone(), AUTO_REQUEST_ID, &revision_id, SECOND_HEAD).await;
    assert_eq!(authorized["intent"]["status"], "Active");
    assert_eq!(authorized["intent"]["revision_id"], revision_id);
    assert_eq!(authorized["intent"]["head_oid"], SECOND_HEAD);
    assert_eq!(authorized["waiting_reason"], "Waiting for CI evaluation");
    assert_eq!(authorized["can_cancel"], true);
    let intent_id = authorized["intent"]["id"].as_str().unwrap();

    let stale_cancel = api_request(
        app.clone(),
        "DELETE",
        &auto_merge_route(AUTO_REQUEST_ID),
        Some(&bearer),
        Some(r#"{"expected_intent_id":"stale-intent"}"#),
    )
    .await;
    assert_eq!(stale_cancel.status(), StatusCode::CONFLICT);

    let canceled = auto_merge_json(
        app.clone(),
        "DELETE",
        AUTO_REQUEST_ID,
        Some(&serde_json::json!({ "expected_intent_id": intent_id }).to_string()),
        StatusCode::OK,
    )
    .await;
    assert_eq!(canceled["intent"]["status"], "Cancelled");
    assert_eq!(canceled["can_cancel"], false);
    assert_eq!(reconcile(&state, unix_now()).await, 0);

    authorize(app.clone(), AUTO_REQUEST_ID, &revision_id, SECOND_HEAD).await;
    let closed = api_request(
        app.clone(),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{AUTO_REQUEST_ID}"),
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK);
    let stopped = auto_merge_json(app, "GET", AUTO_REQUEST_ID, None, StatusCode::OK).await;
    assert_stopped(&stopped, "RequestClosed");
    assert_eq!(recorded_stop_reasons(&recording), ["request_closed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_active_authorization_stops_after_a_new_push() {
    let request_id = "req_auto_merge_pending";
    let (state, revision_id) = open_owner_request(request_id).await;
    let app = router(state.clone());

    let pending = authorize(app.clone(), request_id, &revision_id, SECOND_HEAD).await;
    assert_eq!(pending["intent"]["status"], "Active");
    assert_eq!(pending["waiting_reason"], "Waiting for CI evaluation");

    record_revision(
        &state,
        request_id,
        &test_owner_id(),
        Some(SECOND_HEAD),
        THIRD_HEAD,
        2,
        unix_now(),
    )
    .await;
    reconcile(&state, unix_now() + 10).await;

    let stopped = auto_merge_json(app, "GET", request_id, None, StatusCode::OK).await;
    assert_stopped(&stopped, "RequestChanged");
    assert_eq!(
        stopped["revision_id"],
        "event_req_auto_merge_pending_revision_2"
    );
    assert_eq!(stopped["head_oid"], THIRD_HEAD);

    record_revision(
        &state,
        request_id,
        &test_owner_id(),
        Some(THIRD_HEAD),
        SECOND_HEAD,
        3,
        unix_now(),
    )
    .await;
    let returned_to_authorized_head =
        auto_merge_json(router(state), "GET", request_id, None, StatusCode::OK).await;
    assert_eq!(returned_to_authorized_head["head_oid"], SECOND_HEAD);
    assert_stopped(&returned_to_authorized_head, "RequestChanged");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_merge_fulfills_an_active_authorization() {
    let mut fixture = native_request("private").await;
    let recording = fixture.record();
    let app = fixture.app();
    current_authorization(app.clone(), &fixture.request_id, &fixture.head).await;
    let revised = fixture
        .native
        .revise_files(
            ("private", &owner()),
            &fixture.request_id,
            &[("/auto-merge-revision.txt", b"revised after authorization\n")],
        )
        .await;
    let stopped = auto_merge_json(
        app.clone(),
        "GET",
        &fixture.request_id,
        None,
        StatusCode::OK,
    )
    .await;
    assert_stopped(&stopped, "RequestChanged");
    assert_eq!(recorded_stop_reasons(&recording), ["request_changed"]);
    let (_, active) =
        current_authorization(app.clone(), &fixture.request_id, &revised.head_oid).await;
    assert_eq!(active["intent"]["status"], "Active");

    let (status, merged) = fixture.native.merge_request(&fixture.request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");

    let fulfilled = auto_merge_json(app, "GET", &fixture.request_id, None, StatusCode::OK).await;
    assert_eq!(fulfilled["intent"]["status"], "Fulfilled");
    assert_eq!(fulfilled["intent"]["head_oid"], revised.head_oid);
    assert_eq!(
        fixture.native.main_file("/auto-merge-revision.txt").await,
        Some(b"revised after authorization\n".to_vec())
    );
}

mod reconciliation;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn successful_reconciliation_merges_the_authorized_head_once() {
    let mut fixture = native_request("private").await;
    let recording = fixture.record();
    let app = fixture.app();
    let request_head = fixture.head.clone();
    let (ready, scheduled) =
        current_authorization(app.clone(), &fixture.request_id, &request_head).await;
    assert_eq!(ready["head_oid"], request_head);
    assert_eq!(ready["waiting_reason"], serde_json::Value::Null);
    let seqs_before = fixture.main_seqs().await;

    assert_eq!(scheduled["intent"]["status"], "Active");
    assert_eq!(scheduled["intent"]["head_oid"], request_head);
    assert_eq!(scheduled["can_cancel"], true);

    assert_eq!(reconcile(&fixture.native.state, unix_now()).await, 1);
    let fulfilled = auto_merge_json(app, "GET", &fixture.request_id, None, StatusCode::OK).await;
    assert_eq!(fulfilled["intent"]["status"], "Fulfilled");
    assert_eq!(fulfilled["intent"]["head_oid"], request_head);
    assert_eq!(fulfilled["can_cancel"], false);
    assert_eq!(
        fixture.native.main_file("/auto-merge.txt").await,
        Some(b"merge this head\n".to_vec())
    );
    let mut expected = seqs_before.clone();
    *expected.get_mut(&zone("public")).unwrap() += 1;
    assert_eq!(fixture.main_seqs().await, expected);
    let names = recording.event_names();
    let authorized = names
        .iter()
        .position(|name| *name == "request:auto_merge_authorize")
        .unwrap();
    let merged = names
        .iter()
        .position(|name| *name == "request:request_merge")
        .unwrap();
    assert_eq!(recording.property(authorized, "source"), Some("web".into()));
    assert_eq!(
        recording.property(merged, "merge_mode"),
        Some("auto_merge".into())
    );
    assert_eq!(
        recording.property(merged, "source"),
        Some("auto_merge".into())
    );

    assert_eq!(reconcile(&fixture.native.state, unix_now()).await, 0);
    assert_eq!(fixture.main_seqs().await, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_main_advance_stops_authorization_as_needing_a_main_update() {
    let fixture = native_request("public").await;
    let app = fixture.app();
    let (ready, active) =
        current_authorization(app.clone(), &fixture.request_id, &fixture.head).await;
    assert_eq!(ready["waiting_reason"], serde_json::Value::Null);
    assert_eq!(active["intent"]["status"], "Active");

    let advanced = b"public main advanced\n";
    fixture
        .native
        .push(
            "private",
            &owner(),
            &[upsert("/public-main.txt", advanced)],
            vec![upload(advanced)],
        )
        .await;

    let state = &fixture.native.state;
    let attempt_time = unix_now();
    assert_eq!(reconcile(state, attempt_time).await, 1);
    let stopped = auto_merge_json(app, "GET", &fixture.request_id, None, StatusCode::OK).await;
    assert_stopped(&stopped, "NeedsMainUpdate");
    assert_eq!(reconcile(state, attempt_time + 1).await, 0);
    assert_eq!(fixture.native.main_file("/auto-merge.txt").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_request_pool_restores_from_the_private_replica() {
    let (state, source, remote, request_id, _head, _server) =
        pushed_git_request("thin-private-snapshot", ViewId::parse("private").unwrap()).await;
    for shelf in request_object_shelves(&state, &test_repo_incarnation()) {
        fs::remove_dir_all(shelf).unwrap();
    }
    commit_file(&source, "auto-merge.txt", "second revision\n");
    push_head(&source, &remote, AUTO_REQUEST_NAME, "push second revision");
    let request = state
        .metadata
        .requests()
        .request_for_tests(&request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.change().unwrap().head_oid, git_head_oid(&source));

    let cache_root = state.repository_engine.cache_root().to_path_buf();
    for entry in fs::read_dir(&cache_root).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("revision-")
        {
            fs::remove_dir_all(path).unwrap();
        }
    }
    let revision = state
        .metadata
        .requests()
        .latest_request_revision(&request_id)
        .await
        .unwrap()
        .unwrap();
    let content = crate::git::request_refs::with_request_revision_store_repo(
        &state,
        &test_repo_incarnation(),
        &request,
        &revision,
        |repo, revision| {
            let output = run_git_output(
                Some(repo),
                &["show", &format!("{}:auto-merge.txt", revision.new_head_oid)],
                "read revision file",
            )?;
            Ok(String::from_utf8(output.stdout).unwrap())
        },
    )
    .await
    .unwrap();
    assert_eq!(content, "second revision\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_someone_who_may_merge_can_enable_auto_merge() {
    let actor_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", PUBLIC_AUTO_SUBJECT);
    for (request_id, actor_authors_request, actor_can_cancel) in [
        ("req_public_auto_merge", true, false),
        ("req_auto_merge_narrower", false, true),
    ] {
        let (author_user_id, author_role) = if actor_authors_request {
            (actor_id.clone(), RequestActorRole::Public)
        } else {
            (test_owner_id(), RequestActorRole::Owner)
        };
        let (state, revision_id) = open_request_with_revision(
            request_id,
            author_user_id,
            author_role,
            ViewId::parse("public").unwrap(),
        )
        .await;
        if !actor_authors_request {
            state
                .metadata
                .auth()
                .insert_user_for_tests(test_user(&actor_id, "auto-merge-member", PUBLIC_AUTO_EMAIL))
                .await
                .unwrap();
            state
                .metadata
                .repositories()
                .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
                    repo.collaboration.members.push(test_repository_member(
                        TEST_REPO_ID,
                        actor_id.clone(),
                        RepositoryMemberPermissions {
                            can_push: true,
                            can_change_file_visibility: false,
                            view: ViewId::parse("public").unwrap(),
                        },
                    ));
                })
                .await
                .unwrap();
        }
        let app = router(state.clone());
        let actor_bearer = bearer_header_for(PUBLIC_AUTO_SUBJECT, PUBLIC_AUTO_EMAIL);
        let actor_view = || async {
            expect_json(
                api_request(
                    app.clone(),
                    "GET",
                    &auto_merge_route(request_id),
                    Some(&actor_bearer),
                    None,
                )
                .await,
                StatusCode::OK,
            )
            .await
        };

        assert_eq!(actor_view().await["can_enable"], false, "{request_id}");
        let refused = api_request(
            app.clone(),
            "POST",
            &auto_merge_route(request_id),
            Some(&actor_bearer),
            Some(
                &serde_json::json!({
                    "expected_revision_id": revision_id,
                    "expected_head_oid": SECOND_HEAD,
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{request_id}");
        assert!(
            state
                .metadata
                .requests()
                .request_auto_merge_intent(request_id)
                .await
                .unwrap()
                .is_none()
        );

        let owner_view =
            auto_merge_json(app.clone(), "GET", request_id, None, StatusCode::OK).await;
        assert_eq!(owner_view["can_enable"], true);
        let authorized = authorize(app.clone(), request_id, &revision_id, SECOND_HEAD).await;
        assert_eq!(authorized["intent"]["status"], "Active");

        let read = actor_view().await;
        assert_eq!(read["intent"]["status"], "Active", "{request_id}");
        assert_eq!(read["waiting_reason"], "Waiting for CI evaluation");
        assert_eq!(read["can_enable"], false, "{request_id}");
        assert_eq!(read["can_cancel"], actor_can_cancel, "{request_id}");
    }
}
