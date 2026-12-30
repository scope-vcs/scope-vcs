use crate::support::*;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const EMPTY_ADVERTISEMENT: &str = "001e# service=git-upload-pack\n00000000";

#[test]
fn git_gets_one_rejected_attempt_after_revocation_before_the_token_is_forgotten() {
    let revoked = Arc::new(AtomicBool::new(false));
    let session_checks = Arc::new(AtomicUsize::new(0));
    let (session_revoked, checks) = (revoked.clone(), session_checks.clone());
    let git_revoked = revoked.clone();
    let server = TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get(move || async move {
                    checks.fetch_add(1, Ordering::SeqCst);
                    if session_revoked.load(Ordering::SeqCst) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    Json(session_response("usr_test", "owner", "o@example.test")).into_response()
                }),
            )
            .route(
                "/git/private/owner/repo/info/refs",
                get(move |headers: HeaderMap| async move {
                    advertise(
                        headers.contains_key(header::AUTHORIZATION)
                            && !git_revoked.load(Ordering::SeqCst),
                    )
                }),
            ),
    );
    let cwd = TempDir::new("git-credential");
    let scope = scope_command(cwd.path()).get_program().to_owned();
    let list_refs = || {
        std::process::Command::new("git")
            .current_dir(cwd.path())
            .env("SCOPE_API_URL", &server.api_url)
            .env("XDG_CONFIG_HOME", server.config.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .args(["-c", "credential.helper=", "-c"])
            .arg(format!(
                "credential.helper=!'{}' git-credential",
                scope.to_string_lossy()
            ))
            .args(["-c", "credential.useHttpPath=true", "ls-remote"])
            .arg(format!("{}/git/private/owner/repo", server.api_url))
            .output()
            .unwrap()
    };
    let session_file = server
        .config
        .path()
        .join("scope/sessions")
        .join(scope_cli::auth::session_storage_key(&server.api_url));

    assert_success(&list_refs(), "first fetch");
    assert_success(&list_refs(), "second fetch");
    assert_eq!(session_checks.load(Ordering::SeqCst), 1);

    revoked.store(true, Ordering::SeqCst);
    assert_failure(&list_refs(), "fetch with a revoked token");
    assert_eq!(session_checks.load(Ordering::SeqCst), 1);
    assert!(session_file.exists());

    assert_failure(&list_refs(), "fetch after Git rejected the token");
    assert_eq!(session_checks.load(Ordering::SeqCst), 2);
    assert!(!session_file.exists());
}

#[test]
fn signing_in_first_skips_the_refused_question_and_changes_no_failure() {
    let sessions = Arc::new(Mutex::new(StatusCode::OK));
    let refs = Arc::new(Mutex::new(None));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (session_status, refs_status, seen) = (sessions.clone(), refs.clone(), asked.clone());
    let server = TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get(move || async move {
                    let status = *session_status.lock().unwrap();
                    let body = Json(session_response("usr_test", "owner", "o@example.test"));
                    (status, body)
                }),
            )
            .route(
                "/git/private/owner/repo/info/refs",
                get(move |headers: HeaderMap| async move {
                    let signed_in = headers
                        .get(header::AUTHORIZATION)
                        .is_some_and(|value| value == "Basic c2NvcGU6dGVzdC10b2tlbg==");
                    seen.lock().unwrap().push(signed_in);
                    match *refs_status.lock().unwrap() {
                        Some(status) => StatusCode::into_response(status),
                        None => advertise(signed_in),
                    }
                }),
            ),
    );
    let cwd = TempDir::new("sign-in-first");
    let scope = scope_command(cwd.path()).get_program().to_owned();
    let url = format!("{}/git/private/owner/repo", server.api_url);
    let ask = |setting: &str| {
        let sessions = server.config.path().join("scope/sessions");
        let key = scope_cli::auth::session_storage_key(&server.api_url);
        std::fs::remove_file(sessions.join(format!("{key}.validated"))).ok();
        asked.lock().unwrap().clear();
        let output = std::process::Command::new("git")
            .current_dir(cwd.path())
            .env("LC_ALL", "C")
            .env("SCOPE_API_URL", &server.api_url)
            .env("XDG_CONFIG_HOME", server.config.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .args(["-c", "credential.helper=", "-c"])
            .arg(format!(
                "credential.helper=!'{}' git-credential",
                scope.to_string_lossy()
            ))
            .args(["-c", "credential.useHttpPath=true", "-c"])
            .arg(format!("http.{url}.proactiveAuth={setting}"))
            .args(["ls-remote", &url])
            .output()
            .unwrap();
        let asked = asked.lock().unwrap().clone();
        (output, asked)
    };

    assert_eq!(ask("none").1, [false, true]);
    let (output, asked_first) = ask("basic");
    assert_success(&output, "sign in first");
    assert_eq!(asked_first, [true]);

    for (session, refs_answer) in [
        (StatusCode::SERVICE_UNAVAILABLE, None),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Some(StatusCode::SERVICE_UNAVAILABLE),
        ),
        (
            StatusCode::UNAUTHORIZED,
            Some(StatusCode::SERVICE_UNAVAILABLE),
        ),
        (StatusCode::UNAUTHORIZED, Some(StatusCode::NOT_FOUND)),
        (StatusCode::UNAUTHORIZED, None),
    ] {
        *sessions.lock().unwrap() = session;
        *refs.lock().unwrap() = refs_answer;
        let [today, first] = ["none", "basic"].map(|setting| ask(setting).0);
        assert_failure(&today, "without signing in first");
        assert_eq!(first.status, today.status, "{session} {refs_answer:?}");
        assert_eq!(
            String::from_utf8_lossy(&first.stderr),
            String::from_utf8_lossy(&today.stderr),
            "{session} {refs_answer:?}"
        );
    }
}

fn advertise(authorized: bool) -> Response {
    if !authorized {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"Scope Git\"")],
        )
            .into_response();
    }
    (
        [(
            header::CONTENT_TYPE,
            "application/x-git-upload-pack-advertisement",
        )],
        EMPTY_ADVERTISEMENT,
    )
        .into_response()
}
