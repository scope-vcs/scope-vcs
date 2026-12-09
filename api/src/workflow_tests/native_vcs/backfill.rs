use super::*;
use crate::{
    vcs::backfill::backfill,
    workflow_tests::{fake_github::FakeGitHub, git_request_refs::github_checks::connect_github},
};
use serde_json::Value;
use std::{os::unix::fs::PermissionsExt as _, sync::Arc};

mod anchors;

const FILES: [(&str, &str); 4] = [
    ("README.md", "# imported readme\n"),
    ("run.sh", "#!/bin/sh\necho imported\n"),
    ("secret/key.txt", "imported private key\n"),
    ("src/lib.rs", "pub fn imported() {}\n"),
];

struct Pushed {
    native: Native,
    origin: String,
    _server: TestServer,
    fake: Option<Arc<FakeGitHub>>,
}

async fn pushed_git_repo(label: &str) -> Native {
    pushed(label, false).await.native
}

async fn pushed(label: &str, github: bool) -> Pushed {
    let (mut state, secret) = test_state_with_first_push_token().await;
    cache_test_jwks(&state);
    state.native_vcs_enabled = true;
    let fake = match github {
        true => Some(connect_github(&mut state, &[]).await),
        false => None,
    };
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.repo_config = native_config();
            repo.bump_content_version();
        })
        .await
        .unwrap();
    let (origin, server) = spawn_test_server(&state).await;
    let source = temp_git_repo(label);
    for (path, contents) in FILES {
        let file = source.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, contents).unwrap();
    }
    fs::set_permissions(source.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    run_git(Some(&source), &["add", "-A"], "add backfill files").unwrap();
    commit_all(&source, "seed main before the native backfill");
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}").replacen(
        "http://",
        &format!("http://scope:{secret}@"),
        1,
    );
    run_git(
        Some(&source),
        &["remote", "add", "scope", &remote],
        "add backfill remote",
    )
    .unwrap();
    configure_push_intent_header(&state, &source, &remote, &test_owner_id()).await;
    run_git(
        Some(&source),
        &["push", "-u", "scope", "HEAD:main"],
        "push main before the native backfill",
    )
    .unwrap();
    Pushed {
        native: Native {
            app: router(state.clone()),
            state,
        },
        origin,
        _server: server,
        fake,
    }
}

async fn read(native: &Native, uri: &str, bearer: Option<&str>) -> Value {
    let (status, bytes) = native.call("GET", uri, bearer, None).await;
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    body
}

async fn snapshot(native: &Native, view: &str, bearer: Option<&str>) -> BTreeMap<String, Value> {
    let files = read(
        native,
        &format!("/v1/repos/owner/repo/files?view={view}"),
        bearer,
    )
    .await;
    let mut contents = BTreeMap::new();
    for file in files.as_array().unwrap() {
        let path = file["path"].as_str().unwrap().to_string();
        let content = read(
            native,
            &format!(
                "/v1/repos/owner/repo/files/content?view={view}&path={}",
                path.trim_start_matches('/')
            ),
            bearer,
        )
        .await;
        contents.insert(path, serde_json::json!([file["label"], content["content"]]));
    }
    contents
}

async fn backend(native: &Native) -> String {
    let summary = read(native, "/v1/repos/owner/repo", Some(&owner())).await;
    summary["vcs_backend"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_native_moves_a_pushed_git_main_without_changing_web_reads() {
    let native = pushed_git_repo("native-backfill-moves").await;
    let git_full = snapshot(&native, "private", Some(&owner())).await;
    let git_public = snapshot(&native, "public", None).await;
    assert_eq!(
        git_full.keys().collect::<Vec<_>>(),
        ["/README.md", "/run.sh", "/secret/key.txt", "/src/lib.rs"]
    );
    assert!(!git_public.contains_key("/secret/key.txt"));

    let planned = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, true)
        .await
        .unwrap();
    assert!(planned.dry_run);
    assert_eq!(planned.files, 4);
    assert_eq!(
        planned.zones,
        BTreeMap::from([("private".to_string(), 1), ("public".to_string(), 3)])
    );
    assert_eq!(planned.change_id, None);
    assert_eq!(backend(&native).await, "git");
    assert_eq!(snapshot(&native, "private", Some(&owner())).await, git_full);

    let moved = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    assert!(!moved.already_native);
    let change_id = moved.change_id.clone().unwrap();
    assert_eq!(backend(&native).await, "native");

    assert_eq!(snapshot(&native, "private", Some(&owner())).await, git_full);
    assert_eq!(snapshot(&native, "public", None).await, git_public);
    assert_eq!(
        snapshot(&native, "public", Some(&member())).await,
        git_public
    );

    let entry = read(
        &native,
        &format!("/v1/repos/owner/repo/history/{change_id}?view=private"),
        Some(&owner()),
    )
    .await;
    let script = entry["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "/run.sh")
        .unwrap();
    assert_eq!(script["new_mode"], "100755");
    let opened = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&opened, "private"), ["/secret/key.txt"]);
    assert_eq!(
        manifest_paths(&opened, "public"),
        ["/README.md", "/run.sh", "/src/lib.rs"]
    );

    let again = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    assert!(again.already_native);
    assert_eq!(again.change_id, None);
    let history = read(
        &native,
        "/v1/repos/owner/repo/history?view=private",
        Some(&owner()),
    )
    .await;
    assert_eq!(history["entries"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_native_refuses_repositories_with_native_history_or_unready_main() {
    let native = native().await;
    native.set_backend("git").await;
    let readme = source_blob(&native.state, "left over\n");
    native
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, updated_at_unix)
             VALUES ('{TEST_REPO_ID}', 'public', 0, 0)"
        ))
        .await
        .unwrap();
    native
        .state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            repo.live_files
                .insert(ScopePath::parse("/README.md").unwrap(), readme);
            repo.bump_content_version();
        })
        .await
        .unwrap();
    let error = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .err()
        .unwrap();
    assert_eq!(error.status(), StatusCode::CONFLICT);
    assert!(
        error.operator_diagnostic().contains("native history"),
        "{}",
        error.operator_diagnostic()
    );
    assert_eq!(backend(&native).await, "git");

    let unready = native_with(true, RepoLifecycleState::AwaitingFirstPush).await;
    unready.set_backend("git").await;
    let error = backfill(&unready.state, TEST_REPO_OWNER, TEST_REPO_NAME, true)
        .await
        .err()
        .unwrap();
    assert_eq!(error.status(), StatusCode::CONFLICT);
}

async fn status(native: &Native, method: &str, uri: &str, bearer: Option<&str>) -> StatusCode {
    native.call(method, uri, bearer, None).await.0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_native_hides_a_repository_whose_public_files_later_turn_private() {
    let native = pushed_git_repo("native-backfill-hides").await;
    backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    for uri in [
        "/v1/repos/owner/repo",
        "/v1/repos/owner/repo/files",
        "/v1/repos/owner/repo/history",
    ] {
        assert_eq!(
            status(&native, "GET", uri, None).await,
            StatusCode::OK,
            "{uri}"
        );
    }
    let mut private = native_config();
    private.files.default = zone("private");
    private.files.rules.clear();
    native
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "UPDATE scope_repositories
             SET repo_config = '{}'::jsonb, change_version = change_version + 1,
                 content_version = change_version + 1
             WHERE id = '{TEST_REPO_ID}'",
            serde_json::to_string(&private).unwrap()
        ))
        .await
        .unwrap();
    for uri in [
        "/v1/repos/owner/repo",
        "/v1/repos/owner/repo/files",
        "/v1/repos/owner/repo/files/content?path=README.md",
        "/v1/repos/owner/repo/history",
    ] {
        assert_eq!(
            status(&native, "GET", uri, None).await,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    let profile = read(&native, "/v1/users/owner/repos", None).await;
    assert_eq!(profile["repositories"], serde_json::json!([]));
    let owner_files = read(
        &native,
        "/v1/repos/owner/repo/files?view=private",
        Some(&owner()),
    )
    .await;
    assert_eq!(owner_files.as_array().unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_native_requires_the_flag_and_closed_change_requests_but_not_asks() {
    let native = pushed_git_repo("native-backfill-requests").await;
    let mut disabled = native.state.clone();
    disabled.native_vcs_enabled = false;
    let error = backfill(&disabled, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .err()
        .unwrap();
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(
        error.operator_diagnostic().contains("not enabled"),
        "{}",
        error.operator_diagnostic()
    );
    assert!(
        backfill(&disabled, TEST_REPO_OWNER, TEST_REPO_NAME, true)
            .await
            .unwrap()
            .dry_run
    );

    let body =
        serde_json::json!({"title": "before native", "text_markdown": "asked on Git"}).to_string();
    let (code, bytes) = native
        .call(
            "POST",
            "/v1/repos/owner/repo/requests/asks",
            Some(&owner()),
            Some(body),
        )
        .await;
    let created: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(code, StatusCode::OK, "{created}");
    let ask_id = created["request"]["id"].as_str().unwrap().to_string();
    let planned = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, true).await;
    assert!(planned.unwrap().dry_run);

    let repo = find_repo(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let head = repo.git_head.unwrap().head_oid;
    crate::workflow_tests::requests::create_owner_request(&native.state, "req_backfill", &head)
        .await;
    let error = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, true)
        .await
        .err()
        .unwrap();
    assert_eq!(error.status(), StatusCode::CONFLICT);
    assert!(
        error.operator_diagnostic().contains("open change requests"),
        "{}",
        error.operator_diagnostic()
    );
    assert_eq!(
        status(
            &native,
            "DELETE",
            "/v1/repos/owner/repo/requests/req_backfill",
            Some(&owner())
        )
        .await,
        StatusCode::OK
    );
    backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    assert_eq!(backend(&native).await, "native");
    let ask = read(
        &native,
        &format!("/v1/repos/owner/repo/requests/{ask_id}"),
        Some(&owner()),
    )
    .await;
    assert!(ask.to_string().contains("\"state\":\"Asked\""), "{ask}");
}
