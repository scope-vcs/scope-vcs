use super::*;

async fn cli_basic_headers(state: &AppState) -> HeaderMap {
    let now_unix = unix_now();
    let auth = state.cli_auth();
    let grant = auth
        .create_exchange_grant(
            &test_user(test_owner_id(), TEST_REPO_OWNER, TEST_OWNER_EMAIL),
            now_unix,
        )
        .await
        .unwrap();
    let token = auth
        .exchange_grant(&grant.exchange_token, now_unix)
        .await
        .unwrap()
        .session_token;
    authorization_headers(format!("Basic {}", BASE64.encode(format!("scope:{token}"))))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_clones_take_cli_sessions_and_never_ship_private_objects() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_test_file_zones(&state, &[("/secret.txt", "private")]).await;
    let files = [("/README.md", "hello"), ("/secret.txt", "owner only")];
    seed_main(&state, "initial", &files).await;
    let (origin, _server) = spawn_test_server(&state).await;
    let basic = cli_basic_headers(&state).await[AUTHORIZATION]
        .to_str()
        .unwrap()
        .to_string();
    let private_url = format!("{origin}/git/private/{TEST_REPO_ID}");
    let private = TempGitRepo(unique_test_path("native-private-clone"));
    clone_with_bearer(&private_url, &private, &basic, "clone private view");
    assert_eq!(
        fs::read_to_string(private.join("README.md")).unwrap(),
        "hello"
    );
    assert_eq!(
        fs::read_to_string(private.join("secret.txt")).unwrap(),
        "owner only"
    );
    let secret_oid = git_stdout_text(&private, &["rev-parse", "HEAD:secret.txt"], "read oid")
        .unwrap()
        .trim()
        .to_string();

    let public = TempGitRepo(unique_test_path("native-public-clone"));
    let public_url = format!("{origin}/git/public/{TEST_REPO_ID}");
    run_git(
        None,
        &["clone", &public_url, public.to_str().unwrap()],
        "clone public view",
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(public.join("README.md")).unwrap(),
        "hello"
    );
    assert!(!public.join("secret.txt").exists());
    let probe = run_git_output(Some(&public), &["cat-file", "-e", &secret_oid], "probe").unwrap();
    assert!(!probe.status.success());

    let anonymous = TempGitRepo(unique_test_path("native-anonymous-private-clone"));
    let denied = run_git_output(
        None,
        &[
            "-c",
            "credential.helper=",
            "clone",
            &private_url,
            anonymous.to_str().unwrap(),
        ],
        "clone private view anonymously",
    )
    .unwrap();
    assert!(!denied.status.success());
    assert!(!anonymous.join("secret.txt").exists());
}
