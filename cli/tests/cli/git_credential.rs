use crate::support::*;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use std::sync::{
    Arc,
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
