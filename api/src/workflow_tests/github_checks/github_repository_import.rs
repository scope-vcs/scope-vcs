use super::super::fake_github::{
    ChangeOnGitHub, GOOD_CODE, github_api, github_repository, github_state, user_repository,
};
use super::super::native_vcs::requests::repo_uri;
use super::*;
use axum::{Json, response::IntoResponse};
use serde_json::{Value, json};

const IMPORTED: &str = "/v1/repos/owner/imported";

fn commit(fake: &FakeGitHub, github: &tempfile::TempDir, path: &str) -> String {
    let git = |args: &[&str]| run_git(Some(github.path()), args, "edit GitHub").unwrap();
    if !github.path().join(".git").exists() {
        git(&["init", "--quiet", "-b", "main", "."]);
        git(&["config", "user.name", "Ada Lovelace"]);
        git(&["config", "user.email", "ada@example.test"]);
    }
    fs::write(github.path().join(path), format!("{path}\n")).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", path]);
    let remote = fake.repository_path();
    let push = ["push", "--quiet", "--no-verify", remote.to_str().unwrap()];
    git(&[&push[..], &["HEAD:refs/heads/main"]].concat());
    git_head_oid(github.path())
}

async fn setup_state(state: &AppState) -> String {
    let authorize = "/v1/github/import/authorize";
    let started = state
        .post(authorize, &bearer_header(), json!({}))
        .ok()
        .await;
    let url = url::Url::parse(started["authorize_url"].as_str().unwrap()).unwrap();
    let (_, setup_state) = url.query_pairs().find(|(name, _)| name == "state").unwrap();
    setup_state.into_owned()
}

async fn grant(state: &AppState) -> Value {
    let body = json!({ "state": setup_state(state).await, "code": GOOD_CODE });
    state
        .post("/v1/github/setup", &bearer_header(), body)
        .ok()
        .await
}

fn import(grant: &Value, id: u64, keep_in_sync: bool) -> Value {
    json!({
        "grant": grant["grant"],
        "github_repository_id": id,
        "name": "imported",
        "keep_in_sync": keep_in_sync,
    })
}

async fn send(state: &AppState, body: Value, expected: StatusCode) -> Value {
    let sent = state
        .post("/v1/github/import", &bearer_header(), body)
        .await;
    expect_json(sent, expected).await
}

async fn read(state: &AppState, uri: &str) -> Value {
    state.request("GET", uri, &bearer_header(), None).ok().await
}

async fn sync(state: &AppState) -> Value {
    github::main_sync::sync_due_github_main(state, unix_now())
        .await
        .unwrap();
    read(state, &format!("{IMPORTED}/github")).await["connection"].clone()
}

async fn assert_not_created(state: &AppState) {
    let missing = state.request("GET", IMPORTED, &bearer_header(), None).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn importing_a_github_repository_creates_a_synced_private_one_or_nothing() {
    let (state, fake) = github_state().await;
    let mut public = user_repository(45, "octo/public", true);
    public["private"] = json!(false);
    let installed = (INSTALLATION_ID, public);
    fake.user_repositories
        .lock()
        .unwrap()
        .push(installed.clone());
    fake.installation_repositories
        .lock()
        .unwrap()
        .push(installed);
    let github = tempfile::tempdir().unwrap();
    commit(&fake, &github, "first.txt");

    let granted = grant(&state).await;
    assert_eq!(granted["owner_handle"], "owner");
    assert_eq!(granted["repo_name"], Value::Null);
    let for_a_repository = github_api(
        &state,
        "POST",
        "",
        &bearer_header(),
        Some(json!({
            "grant": granted["grant"],
            "github_repository_id": GITHUB_REPOSITORY_ID,
            "run_import_count": 0,
        })),
    );
    assert_eq!(for_a_repository.await.status(), StatusCode::FORBIDDEN);
    send(&state, import(&granted, 46, true), StatusCode::FORBIDDEN).await;
    send(&state, import(&granted, 45, true), StatusCode::CONFLICT).await;
    send(&state, import(&granted, 45, false), StatusCode::OK).await;
    let unapproved = read(&state, &format!("{IMPORTED}/github")).await;
    assert_eq!(unapproved["connection"]["public_confirmed"], false);
    state
        .request("DELETE", IMPORTED, &bearer_header(), None)
        .ok()
        .await;
    connect_test_repository(&state, GITHUB_REPOSITORY_ID, "octo/checks", 0).await;
    let mut taken = import(&granted, GITHUB_REPOSITORY_ID, true);
    taken["team_view"] = json!(true);
    send(&state, taken.clone(), StatusCode::CONFLICT).await;
    assert_not_created(&state).await;

    github_api(&state, "DELETE", "", &bearer_header(), None)
        .ok()
        .await;
    let created = send(&state, taken.clone(), StatusCode::OK).await;
    assert_eq!(created["name"], "imported");
    assert_eq!(created["lifecycle_state"], "AwaitingFirstPush");
    send(&state, taken, StatusCode::CONFLICT).await;
    let connection = sync(&state).await;
    assert_eq!(connection["main_sync"]["state"], "succeeded");
    assert_eq!(connection["main_publication"]["enabled"], true);
    let ready = read(&state, IMPORTED).await;
    assert_eq!(ready["lifecycle_state"], "Ready");
    assert_eq!(ready["zones"], json!(["public", "private", "team"]));
    assert_eq!(ready["views"][2]["zones"], json!(["public", "team"]));
    assert_eq!(ready["views"][2]["readers"], "assigned");
    let files = read(&state, &format!("{IMPORTED}/files?view=team")).await;
    assert_eq!(files, json!([]));
    let other = bearer_header_for("user_outsider", "outsider@example.test");
    let hidden = state.request("GET", IMPORTED, &other, None).await;
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
}

fn install(fake: &FakeGitHub, installation: u64, id: u64, full_name: &str) {
    let mut installed = fake.installation_repositories.lock().unwrap();
    installed.push((installation, github_repository(id, full_name)));
}

fn remove_from_installation(fake: &FakeGitHub) {
    let mut installed = fake.installation_repositories.lock().unwrap();
    installed.retain(|(_, repository)| repository["id"] != GITHUB_REPOSITORY_ID);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_needs_github_to_grant_that_very_repository_before_and_during_it() {
    let (state, fake) = github_state().await;
    let import = import(&grant(&state).await, GITHUB_REPOSITORY_ID, true);
    let turn = |state| {
        move |fake: &FakeGitHub| {
            let mut states = fake.installation_states.lock().unwrap();
            states.insert(INSTALLATION_ID, state);
        }
    };
    let changes: [(ChangeOnGitHub, StatusCode); 5] = [
        (Box::new(remove_from_installation), StatusCode::FORBIDDEN),
        (
            Box::new(|fake| {
                remove_from_installation(fake);
                install(fake, INSTALLATION_ID, 77, GITHUB_FULL_NAME);
            }),
            StatusCode::FORBIDDEN,
        ),
        (
            Box::new(|fake| {
                remove_from_installation(fake);
                install(fake, 8, GITHUB_REPOSITORY_ID, "new-owner/checks");
            }),
            StatusCode::FORBIDDEN,
        ),
        (
            Box::new(turn(InstallationState::Uninstalled)),
            StatusCode::FORBIDDEN,
        ),
        (
            Box::new(turn(InstallationState::Suspended)),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ];
    for (change, refusal_once_changed) in changes {
        *fake.after_limited_token.lock().unwrap() = Some(change);
        send(&state, import.clone(), StatusCode::FORBIDDEN).await;
        assert!(fake.after_limited_token.lock().unwrap().is_none());
        assert_not_created(&state).await;
        send(&state, import.clone(), refusal_once_changed).await;
        assert_not_created(&state).await;
        fake.installation_states.lock().unwrap().clear();
        fake.installation_repositories.lock().unwrap().clear();
        install(
            &fake,
            INSTALLATION_ID,
            GITHUB_REPOSITORY_ID,
            GITHUB_FULL_NAME,
        );
    }

    let other = github_repository(77, GITHUB_FULL_NAME);
    let token = json!({ "token": "limited", "expires_at": "2099-01-01T00:00:00Z" });
    let listing = |repositories: Value| {
        let mut answer = token.clone();
        answer["repositories"] = repositories;
        Json(answer).into_response()
    };
    let failing = |status: StatusCode| (status, Json(json!({ "message": "no" }))).into_response();
    let right = || {
        listing(json!([github_repository(
            GITHUB_REPOSITORY_ID,
            GITHUB_FULL_NAME
        )]))
    };
    let answers = [
        (listing(json!([other])), StatusCode::FORBIDDEN),
        (listing(json!([])), StatusCode::FORBIDDEN),
        (
            failing(StatusCode::UNPROCESSABLE_ENTITY),
            StatusCode::FORBIDDEN,
        ),
        (failing(StatusCode::NOT_FOUND), StatusCode::FORBIDDEN),
        (
            Json(token.clone()).into_response(),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            failing(StatusCode::FORBIDDEN),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            failing(StatusCode::BAD_GATEWAY),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ];
    for (answer, expected) in answers {
        fake.limited_token_answers
            .lock()
            .unwrap()
            .extend([right(), answer]);
        send(&state, import.clone(), expected).await;
        assert!(fake.limited_token_answers.lock().unwrap().is_empty());
        assert_not_created(&state).await;
    }

    *fake.after_limited_token.lock().unwrap() = Some(Box::new(|fake| {
        remove_from_installation(fake);
        install(fake, INSTALLATION_ID, GITHUB_REPOSITORY_ID, "octo/renamed");
    }));
    send(&state, import, StatusCode::OK).await;
    assert_eq!(fake.installation_list_reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn setup_lists_every_page_in_order_or_fails() {
    let (state, fake) = github_state().await;
    let names = (0..1_050).map(|index| format!("octo/project-{index}"));
    let repositories = names
        .clone()
        .zip(1_000..)
        .map(|(name, id)| (INSTALLATION_ID, user_repository(id, &name, true)));
    *fake.user_repositories.lock().unwrap() = repositories.collect();
    let listed = grant(&state).await["repositories"].clone();
    let listed = listed.as_array().unwrap().iter();
    let listed = listed.map(|repository| repository["full_name"].as_str().unwrap().to_string());
    assert_eq!(
        listed.collect::<Vec<_>>(),
        names.take(1_000).collect::<Vec<_>>()
    );

    fake.failing_user_page.store(7, Ordering::SeqCst);
    let body = json!({ "state": setup_state(&state).await, "code": GOOD_CODE });
    let failed = state.post("/v1/github/setup", &bearer_header(), body).await;
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_time_import_can_be_retried_and_leaves_no_link_to_github() {
    let (state, fake) = github_state().await;
    let once = import(&grant(&state).await, GITHUB_REPOSITORY_ID, false);
    send(&state, once.clone(), StatusCode::OK).await;
    let retry = async || {
        let main_sync = format!("{IMPORTED}/github/main-sync");
        let on = Some(r#"{ "enabled": true }"#);
        let retried = state.request("PUT", main_sync, &bearer_header(), on);
        retried.ok().await["connection"].clone()
    };
    let failed = sync(&state).await;
    assert_eq!(failed["main_sync"]["state"], "failed", "{failed}");
    let publish = format!("{IMPORTED}/github/main-publication");
    let on = Some(r#"{ "enabled": true }"#);
    let refused = state.request("PUT", publish, &bearer_header(), on).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let repositories = state.metadata.repositories();
    let public = repositories.apply_github_repository_visibility(GITHUB_REPOSITORY_ID, false);
    public.await.unwrap();
    assert_eq!(retry().await["main_publication"]["enabled"], false);
    assert_eq!(sync(&state).await["main_sync"]["state"], "failed");

    let github = tempfile::tempdir().unwrap();
    let head = commit(&fake, &github, "first.txt");
    retry().await;
    assert_eq!(sync(&state).await, Value::Null);
    push_pass(&state, unix_now()).await;
    assert_eq!(fake.branch_head("main"), Some(head));
    assert_eq!(read(&state, IMPORTED).await["lifecycle_state"], "Ready");

    state
        .request("DELETE", IMPORTED, &bearer_header(), None)
        .ok()
        .await;
    run_git(
        Some(&fake.repository_path()),
        &["update-ref", "-d", "refs/heads/main"],
        "empty GitHub",
    )
    .unwrap();
    let again = import(&grant(&state).await, GITHUB_REPOSITORY_ID, false);
    send(&state, again, StatusCode::OK).await;
    assert_eq!(sync(&state).await["main_sync"]["state"], "failed");
    let repo = find_repo(&state, "owner", "imported").await.unwrap();
    let pushed = crate::vcs::seed::SeedCommit {
        id: "pushed",
        message: "pushed",
        occurred_at_unix: 1,
    };
    crate::vcs::seed::commit_main(&state, &repo, pushed, &[("/pushed.txt", "pushed")])
        .await
        .unwrap();
    push_pass(&state, unix_now()).await;
    assert_eq!(sync(&state).await, Value::Null);
    assert_eq!(fake.branch_head("main"), None);

    state
        .request("DELETE", IMPORTED, &bearer_header(), None)
        .ok()
        .await;
    let abandoned = import(&grant(&state).await, GITHUB_REPOSITORY_ID, false);
    send(&state, abandoned, StatusCode::OK).await;
    let off = Some(r#"{ "enabled": false }"#);
    let main_sync = format!("{IMPORTED}/github/main-sync");
    let ended = state.request("PUT", main_sync, &bearer_header(), off);
    assert_eq!(ended.ok().await["connection"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_files_come_in_with_an_import_and_again_after_deleting_it() {
    let (state, fake) = github_state().await;
    let github = tempfile::tempdir().unwrap();
    commit(&fake, &github, "CLAUDE.md");
    let granted = grant(&state).await;
    for _ in 0..2 {
        let created = import(&granted, GITHUB_REPOSITORY_ID, true);
        send(&state, created, StatusCode::OK).await;
        let connection = sync(&state).await;
        assert_eq!(connection["main_sync"]["state"], "succeeded");
        assert_eq!(read(&state, IMPORTED).await["lifecycle_state"], "Ready");
        state
            .request("DELETE", IMPORTED, &bearer_header(), None)
            .ok()
            .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_never_reach_github_through_a_one_time_import() {
    let (native, fake) = connected_native(&[REQUIRED_CHECK]).await;
    let waiting = format!(
        "INSERT INTO scope_github_main_syncs (repo_id, github_repository_id, enabled_by_user_id,
            state, attempts, last_error, run_again, next_attempt_at_unix, queued_at_unix,
            finished_at_unix, ends_after_import)
         VALUES ('{TEST_REPO_ID}', {GITHUB_REPOSITORY_ID}, '{}', 'failed', 1, 'no main', FALSE,
            1, 1, {}, TRUE)",
        test_owner_id(),
        unix_now(),
    );
    let admin = native.state.metadata.admin();
    admin.execute_for_tests(&waiting).await.unwrap();
    let request = OwnerRequest::start(native, fake, ("private", owner()), "early").await;
    request.revise("private work\n").await;
    request.native.submit(&owner(), &request.request_id).await;
    request.settle().await;
    assert_eq!(push_pass(&request.state, unix_now()).await, 0);

    let repositories = request.state.metadata.repositories();
    let public = repositories.apply_github_repository_visibility(GITHUB_REPOSITORY_ID, false);
    public.await.unwrap();
    let confirm = github_api(
        &request.state,
        "POST",
        "/public-confirmation",
        &bearer_header(),
        None,
    );
    confirm.ok().await;
    assert_eq!(push_pass(&request.state, unix_now()).await, 0);
    let close = repo_uri(&format!("requests/{}", request.request_id));
    request
        .state
        .request("DELETE", close, &owner(), None)
        .ok()
        .await;
    assert_eq!(push_pass(&request.state, unix_now()).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_lands_while_another_repository_is_still_downloading() {
    let (state, fake) = github_state().await;
    let slow = (INSTALLATION_ID, user_repository(45, "octo/slow", true));
    for listed in [&fake.user_repositories, &fake.installation_repositories] {
        listed.lock().unwrap().push(slow.clone());
    }
    fake.create_repository("octo/slow");
    let github = tempfile::tempdir().unwrap();
    commit(&fake, &github, "first.txt");
    let slow = fake.repository_path_of("octo/slow");
    let push = [
        "push",
        "--quiet",
        slow.to_str().unwrap(),
        "HEAD:refs/heads/main",
    ];
    run_git(Some(github.path()), &push, "fill the slow repository").unwrap();
    let (head, kept) = (slow.join("HEAD"), slow.join("HEAD.kept"));
    fs::rename(&head, &kept).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &head, rustix::fs::Mode::RWXU).unwrap();

    let granted = grant(&state).await;
    let mut import_slow = import(&granted, 45, true);
    import_slow["name"] = json!("slow");
    send(&state, import_slow, StatusCode::OK).await;
    let downloading = tokio::spawn({
        let state = state.clone();
        async move { github::main_sync::sync_due_github_main(&state, unix_now()).await }
    });
    let pipe = tokio::task::spawn_blocking({
        let head = head.clone();
        move || fs::OpenOptions::new().write(true).open(head).unwrap()
    });
    let mut pipe = pipe.await.unwrap();

    let import = import(&granted, GITHUB_REPOSITORY_ID, true);
    send(&state, import, StatusCode::OK).await;
    assert_eq!(sync(&state).await["main_sync"]["state"], "succeeded");
    let slow = "/v1/repos/owner/slow";
    let waiting = read(&state, slow).await;
    assert_eq!(waiting["lifecycle_state"], "AwaitingFirstPush");
    let status = read(&state, &format!("{slow}/github")).await;
    let progress = &status["connection"]["main_sync"];
    assert_eq!(progress["state"], "running");
    assert_eq!(progress["import_paths"], json!(["/docs/**", "/first.txt"]));

    fs::rename(&kept, &head).unwrap();
    std::io::Write::write_all(&mut pipe, &fs::read(&head).unwrap()).unwrap();
    drop(pipe);
    assert_eq!(downloading.await.unwrap().unwrap(), 1);
    assert_eq!(read(&state, slow).await["lifecycle_state"], "Ready");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_larger_than_one_push_lands_in_full() {
    let (state, fake) = github_state().await;
    let github = tempfile::tempdir().unwrap();
    for (file, byte) in [("a.bin", 1), ("b.bin", 2)] {
        fs::write(github.path().join(file), vec![byte; 25 * 1024 * 1024]).unwrap();
    }
    let reserved = github.path().join(".scope");
    fs::create_dir(&reserved).unwrap();
    fs::rename(github.path().join("a.bin"), reserved.join("a.bin")).unwrap();
    commit(&fake, &github, "first.txt");
    let mut body = import(&grant(&state).await, GITHUB_REPOSITORY_ID, false);
    body["team_view"] = json!(true);
    send(&state, body, StatusCode::OK).await;
    let failed = sync(&state).await;
    assert_eq!(failed["main_sync"]["state"], "failed");
    assert!(failed["main_sync"]["import_paths"].is_null());
    assert_eq!(
        read(&state, IMPORTED).await["lifecycle_state"],
        "AwaitingFirstPush"
    );
    let pending = state
        .metadata
        .native_vcs()
        .expired_pending_slabs(None, i64::MAX, 10)
        .await
        .unwrap();
    assert!(pending.is_empty());
    fs::rename(reserved.join("a.bin"), github.path().join("a.bin")).unwrap();
    commit(&fake, &github, "first.txt");
    let retry = format!("{IMPORTED}/github/main-sync");
    state
        .request(
            "PUT",
            retry,
            &bearer_header(),
            Some(r#"{ "enabled": true }"#),
        )
        .ok()
        .await;
    assert_eq!(sync(&state).await, Value::Null);
    let repo = read(&state, IMPORTED).await;
    assert_eq!(repo["lifecycle_state"], "Ready");
    let files = read(&state, &format!("{IMPORTED}/files?view=private")).await;
    let paths = super::super::native_vcs::requests::paths(&files);
    assert_eq!(paths, ["/a.bin", "/b.bin", "/first.txt"]);
    assert_eq!(
        read(&state, &format!("{IMPORTED}/files?view=team")).await,
        json!([])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_private_one_time_import_can_preserve_agent_tools() {
    use scope_vcs::FileMode;
    use std::os::unix::{fs::PermissionsExt, fs::symlink};
    let (state, fake) = github_state().await;
    let github = tempfile::tempdir().unwrap();
    let dir = github.path();
    fs::create_dir_all(dir.join(".agents/skills")).unwrap();
    fs::create_dir_all(dir.join(".claude")).unwrap();
    let script = dir.join(".agents/skills/build.sh");
    fs::write(&script, "exit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    symlink("../.agents/skills", dir.join(".claude/skills")).unwrap();
    commit(&fake, &github, "first.txt");
    let mut body = import(&grant(&state).await, GITHUB_REPOSITORY_ID, false);
    body["preserve_agent_tools"] = json!(true);
    body["keep_in_sync"] = json!(true);
    send(&state, body.clone(), StatusCode::BAD_REQUEST).await;
    body["keep_in_sync"] = json!(false);
    body["file_default_zone"] = json!("public");
    send(&state, body.clone(), StatusCode::BAD_REQUEST).await;
    assert_not_created(&state).await;
    body["file_default_zone"] = json!("private");
    body["preserve_agent_tools"] = json!(false);
    send(&state, body.clone(), StatusCode::OK).await;
    let failed = sync(&state).await;
    assert_eq!(failed["main_sync"]["agent_tools_blocked"], true, "{failed}");
    let retry = format!("{IMPORTED}/github/main-sync");
    let consent = Some(r#"{ "enabled": true, "preserve_agent_tools": true }"#);
    let other = bearer_header_for("user_outsider", "outsider@example.test");
    let denied = state.request("PUT", &retry, &other, consent).await;
    assert!(!denied.status().is_success());
    state
        .request("PUT", &retry, &bearer_header(), consent)
        .ok()
        .await;
    assert_eq!(sync(&state).await, Value::Null);
    let repo = find_repo(&state, "owner", "imported").await.unwrap();
    let zone = scope_domain::views::ZoneId::parse("private").unwrap();
    let entries = state
        .metadata
        .native_vcs()
        .zone_entries_at(&repo.record.id, &zone, 1)
        .await
        .unwrap();
    let mode = |path: &str| {
        entries
            .iter()
            .find(|entry| entry.path.as_str() == path)
            .unwrap()
            .mode
    };
    assert_eq!(mode("/.agents/skills/build.sh"), FileMode::Executable);
    assert_eq!(mode("/.claude/skills"), FileMode::Symlink);

    state
        .request("DELETE", IMPORTED, &bearer_header(), None)
        .ok()
        .await;
    body["preserve_agent_tools"] = json!(true);
    symlink("../../escape", dir.join(".claude/unsafe")).unwrap();
    commit(&fake, &github, "next.txt");
    send(&state, body, StatusCode::OK).await;
    let failed = sync(&state).await;
    assert!(
        failed["main_sync"]["error"]
            .as_str()
            .unwrap()
            .contains("/.claude/unsafe"),
        "{failed}"
    );
    assert_eq!(
        read(&state, IMPORTED).await["lifecycle_state"],
        "AwaitingFirstPush"
    );
}
