use super::request_discussions::{CONTRIBUTOR_ID, MAINTAINER_ID};
use super::*;
use crate::{dependency_analysis::analyze_claim_for_tests, persistence::unix_now};
use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, StatusCode, header::AUTHORIZATION},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use scope_api_contract::routes;
use scope_domain::{dependency_analysis::DEPENDENCY_ANALYZER_VERSION, requests::RequestState};
use serde_json::Value;
use std::{path::Path, process::Command};
use tower::ServiceExt;

fn seed_user() -> DevSeedUser {
    DevSeedUser {
        email: "dev@example.com".to_string(),
        handle: "dev".to_string(),
    }
}

const PUBLIC_DEMO_UPDATE_ID: &str = "99e8891395874d8c4644d6bb4df29daa";

fn native_state() -> AppState {
    let mut state = AppState::test_state();
    state.native_vcs_enabled = true;
    state
}

async fn seeded() -> AppState {
    let state = native_state();
    seed(&state, seed_user()).await.unwrap();
    seed(&state, seed_user()).await.unwrap();
    state
}

fn entries(history: &Value) -> Vec<(String, String, Option<i64>)> {
    let entries = history["entries"].as_array().unwrap().iter();
    let entry = |entry: &Value| {
        let text = |key: &str| entry[key].as_str().unwrap().to_string();
        let at = entry["occurred_at_unix"].as_i64();
        (text("id"), text("message"), at)
    };
    entries.map(entry).collect()
}

async fn mutate_seeded_catalog(state: &AppState, owner: &UserAccount) {
    let repositories = state.metadata.repositories();
    let update_demo = repositories.repository("dev", "update-demo").await;
    let update_demo = update_demo.unwrap().unwrap();
    let files = [("/docs/drift.md", "# Drift\n")];
    let drift = native::SeedCommit {
        id: "drift",
        message: "Drift away from the seed",
        occurred_at_unix: 1_900_000_000,
    };
    native::commit_main(state, &update_demo, drift, &files)
        .await
        .unwrap();
    let extra = repo(owner, "extra-repo").unwrap();
    repositories
        .replace_repository_for_tests(extra)
        .await
        .unwrap();
    let requests = state.metadata.requests();
    let held = requests.request_by_id("req_demo_held").await.unwrap();
    let mut stored = held.unwrap().stored();
    stored.id = "req_extra_after_seed".to_string();
    stored.change.as_mut().unwrap().branch_name = "extra-after-seed".to_string();
    let extra = Request::restore(stored).unwrap();
    requests.insert_request_for_tests(extra).await.unwrap();
}

async fn session(state: &AppState, handle: &str) -> String {
    let user = actor_account(seed_user(), handle).unwrap();
    let (auth, now) = (state.cli_auth(), unix_now().unwrap());
    let grant = auth.create_exchange_grant(&user, now).await.unwrap();
    let token = auth.exchange_grant(&grant.exchange_token, now).await;
    token.unwrap().session_token
}

async fn get(state: &AppState, uri: &str, token: Option<&str>) -> Value {
    let mut request = HttpRequest::builder().uri(uri);
    if let Some(token) = token {
        request = request
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(
                scope_api_contract::CLI_PROTOCOL_HEADER,
                scope_api_contract::CLI_PROTOCOL_VERSION,
            );
    }
    let request = request.body(Body::empty()).unwrap();
    let response = crate::app::router(state.clone()).oneshot(request);
    let response = response.await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 16 * 1024 * 1024).await;
    let body = serde_json::from_slice(&body.unwrap()).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    body
}

fn paths(values: &Value) -> Vec<&str> {
    let values = values.as_array().unwrap().iter();
    values.map(|file| file["path"].as_str().unwrap()).collect()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "credential.helper="])
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {stderr}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn local_dev_actor_lookup_is_limited_to_seeded_identities() {
    let actor = |handle| actor_account(seed_user(), handle).map(|actor| actor.id);
    assert_eq!(actor("dev"), Some(seed_user_account(seed_user()).id));
    assert_eq!(actor("river-contributor").unwrap(), CONTRIBUTOR_ID);
    assert_eq!(actor("maya-maintainer").unwrap(), MAINTAINER_ID);
    assert!(actor("unknown").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seed_stores_every_repository_and_request_in_native_scope_vcs() {
    let state = seeded().await;
    let admin = state.metadata.admin();
    for table in [
        "scope_git_heads",
        "scope_git_pool_packs",
        "scope_projection_read_models WHERE head_oid IS NOT NULL",
    ] {
        let rows = admin.row_count_for_tests(table).await.unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    let repositories = state.metadata.repositories();
    let names = ["public-demo", "update-demo"].into_iter();
    let fixtures = dependency_repositories::REPOSITORIES.iter();
    for name in names.chain(fixtures.map(|fixture| fixture.name)) {
        let repo = repositories.repository("dev", name).await.unwrap().unwrap();
        assert_eq!(repo.record.vcs_backend, VcsBackend::Native, "{name}");
        assert_eq!(repo.record.lifecycle_state, RepoLifecycleState::Ready);
        assert!(
            repo.git_head.is_none() && repo.live_files.is_empty(),
            "{name}"
        );
        assert!(repo.graph.commits.is_empty(), "{name}");
    }

    let requests = state.metadata.requests();
    let native = state.metadata.native_vcs();
    let ready = requests.request_by_id("req_demo_ready").await.unwrap();
    let ready = ready.unwrap();
    let latest = native.latest_request_revision(&ready.id).await.unwrap();
    let latest = latest.unwrap();
    assert_eq!(latest.revision_id, "event_req_demo_ready_revision_4");
    assert_eq!(latest.head_oid, ready.change().unwrap().head_oid);
    assert_eq!(ready.state(), RequestState::Open);
    let events = state.metadata.requests().request_events_for_tests().await;
    let last_event_at = events
        .unwrap()
        .into_iter()
        .filter(|event| event.id.starts_with("event_req_demo_ready_"))
        .map(|event| event.created_at_unix)
        .max()
        .unwrap();
    assert!(ready.submitted_at_unix().unwrap() > last_event_at);
    assert!(ready.updated_at_unix >= ready.submitted_at_unix().unwrap());
    let anchor = native.request_revision(&ready.id, "event_req_demo_ready_revision_2");
    assert!(anchor.await.unwrap().is_some());

    let accepted = requests.request_by_id("req_demo_accepted").await.unwrap();
    let accepted = accepted.unwrap();
    let main = native.main_state(&accepted.repo_id).await.unwrap().unwrap();
    assert_eq!(accepted.state(), RequestState::Merged);
    assert_eq!(accepted.merged_main_oid(), Some(main.main_oid.as_str()));
    assert_eq!(
        accepted.merged_head_oid(),
        Some(accepted.change().unwrap().head_oid.as_str())
    );
    for (id, state_name) in [
        ("req_demo_working", RequestState::Draft),
        ("req_demo_held", RequestState::Open),
        ("req_demo_rejected", RequestState::Closed),
        ("req_demo_asked_draft", RequestState::Asked),
    ] {
        let request = requests.request_by_id(id).await.unwrap().unwrap();
        assert_eq!(request.state(), state_name, "{id}");
        let revision = native.latest_request_revision(id).await.unwrap().unwrap();
        assert_eq!(revision.head_oid, request.change().unwrap().head_oid);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seed_commits_quietly_with_deterministic_update_ids_and_times() {
    let state = native_state();
    let public_id = scope_domain::repository::repo_id("dev", "public-demo");
    let update_id = scope_domain::repository::repo_id("dev", "update-demo");
    let mut public_events = state.repo_events.subscribe(&public_id);
    let mut update_events = state.repo_events.subscribe(&update_id);
    seed(&state, seed_user()).await.unwrap();
    assert!(public_events.try_recv().is_err());
    assert!(update_events.try_recv().is_err());
    assert_eq!(
        native::seed_change_id("dev-public-1").to_hex(),
        PUBLIC_DEMO_UPDATE_ID
    );
    let public = get(&state, "/v1/repos/dev/public-demo/history", None).await;
    let expected = (
        PUBLIC_DEMO_UPDATE_ID.to_string(),
        "Projected public update".to_string(),
        None,
    );
    assert_eq!(entries(&public), [expected]);
    let owner = session(&state, "dev").await;
    let uri = "/v1/repos/dev/update-demo/history?view=private";
    let private = get(&state, uri, Some(&owner)).await;
    let update = |id: &str, message: &str, at| {
        let id = native::seed_change_id(id).to_hex();
        (id, message.to_string(), at)
    };
    assert_eq!(
        entries(&private),
        [
            update("dev-update-2", "Document release flow", Some(1_700_000_010)),
            update("dev-update-1", "Seed update demo", Some(1_700_000_000)),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reseeding_after_drift_restores_the_seeded_catalog() {
    let state = native_state();
    seed(&state, seed_user()).await.unwrap();
    let owner = session(&state, "dev").await;
    let uri = "/v1/repos/dev/update-demo/history?view=private";
    let before = get(&state, uri, Some(&owner)).await;
    let requests = state.metadata.requests();
    let ready = requests.request_by_id("req_demo_ready").await.unwrap();
    mutate_seeded_catalog(&state, &seed_user_account(seed_user())).await;
    seed(&state, seed_user()).await.unwrap();
    let owner = session(&state, "dev").await;
    assert_eq!(get(&state, uri, Some(&owner)).await, before);
    let repositories = state.metadata.repositories();
    let count = repositories.repository_count_for_tests().await.unwrap();
    assert_eq!(
        count,
        2 + dependency_repositories::REPOSITORIES.len() as u64
    );
    let extra = repositories.repository("dev", "extra-repo").await.unwrap();
    assert!(extra.is_none());
    let extra = requests
        .request_by_id("req_extra_after_seed")
        .await
        .unwrap();
    assert!(extra.is_none());
    let reseeded = requests.request_by_id("req_demo_ready").await.unwrap();
    assert_eq!(reseeded, ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeded_native_repositories_serve_web_reads_requests_and_discussions() {
    let state = seeded().await;
    let owner = session(&state, "dev").await;
    let public = get(&state, "/v1/repos/dev/public-demo/files", None).await;
    assert_eq!(paths(&public), ["/README.html", "/src/app.ts"]);
    let uri = "/v1/repos/dev/public-demo/files?view=private";
    let private = get(&state, uri, Some(&owner)).await;
    assert_eq!(
        paths(&private),
        ["/README.html", "/internal/plan.md", "/src/app.ts"]
    );
    let uri = "/v1/repos/dev/public-demo/files/content?path=README.html";
    let landing = get(&state, uri, None).await;
    let landing = landing["content"]["text"].as_str().unwrap();
    assert!(landing.contains("Public by design."));

    let messages = |history: &Value| {
        let entries = history["entries"].as_array().unwrap().iter();
        let messages = entries.map(|entry| entry["message"].as_str().unwrap());
        messages.map(str::to_string).collect::<Vec<_>>()
    };
    let history = get(&state, "/v1/repos/dev/update-demo/history", None).await;
    assert_eq!(
        messages(&history),
        ["Document release flow", "Projected public update"]
    );
    let uri = "/v1/repos/dev/update-demo/history?view=private";
    let private = get(&state, uri, Some(&owner)).await;
    assert_eq!(
        messages(&private),
        ["Document release flow", "Seed update demo"]
    );

    let ready = routes::repo_request("dev", "update-demo", "req_demo_ready");
    let changes = get(&state, &format!("{ready}/changes"), Some(&owner)).await;
    assert_eq!(
        paths(&changes["comparison"]["files"]),
        ["docs/retries.md", "src/retry.ts", "tests/retry.test.ts"]
    );
    let timeline = get(&state, &format!("{ready}/timeline"), Some(&owner)).await;
    let timeline = timeline.to_string();
    for expected in [
        "discussion_demo_revision_jitter",
        "event_req_demo_ready_revision_2",
        "discussion_demo_retry_cap",
    ] {
        assert!(timeline.contains(expected), "{expected}: {timeline}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeded_dependency_repositories_analyze_on_native_main() {
    let state = seeded().await;
    let jobs = state.metadata.jobs();
    let claim = || {
        jobs.claim_dependency_analysis("seed", DEPENDENCY_ANALYZER_VERSION, unix_now().unwrap(), 60)
    };
    let mut analyzed = 0;
    while let Some(claim) = claim().await.unwrap() {
        assert!(claim.files.iter().all(|file| file.native.is_some()));
        analyze_claim_for_tests(&state, claim).await.unwrap();
        analyzed += 1;
    }
    assert!(analyzed >= dependency_repositories::REPOSITORIES.len());
    let owner = session(&state, "dev").await;
    let route = routes::repo_dependency_file("dev", "dependency-gallery");
    let uri = format!("{route}?path=src/chain/b.ts");
    let file = get(&state, &uri, Some(&owner)).await;
    assert_eq!(file["status"], "Ready", "{file}");
    let dependencies = file["file"]["direct_dependencies"].as_array().unwrap();
    let keys = dependencies
        .iter()
        .map(|edge| edge["key"].as_str().unwrap());
    assert_eq!(keys.collect::<Vec<_>>(), ["internal/chain/c.ts"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeded_native_repositories_clone_and_fetch_over_git() {
    let state = seeded().await;
    let owner = session(&state, "dev").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = crate::app::router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let basic = BASE64.encode(format!("scope:{owner}"));
    let header = format!("http.extraHeader=Authorization: Basic {basic}");
    let (public_url, private_url) = (
        format!("{origin}/git/public/dev/update-demo"),
        format!("{origin}/git/private/dev/update-demo"),
    );
    let cloned = tokio::task::spawn_blocking(move || {
        let dir = root.path();
        git(dir, &["clone", "--quiet", &public_url, "public"]);
        git(
            dir,
            &["-c", &header, "clone", "--quiet", &private_url, "private"],
        );
        git(&dir.join("public"), &["fetch", "--quiet", "origin"]);
        let log = git(&dir.join("private"), &["log", "--format=%s", "main"]);
        let exists = |path: &str| dir.join(path).exists();
        let visible = [
            exists("public/docs/release.md"),
            exists("public/internal/notes.md"),
            exists("private/internal/notes.md"),
        ];
        (log, visible)
    })
    .await
    .unwrap();
    server.abort();
    assert_eq!(cloned.0, "Document release flow\nSeed update demo");
    assert_eq!(cloned.1, [true, false, true]);
}
