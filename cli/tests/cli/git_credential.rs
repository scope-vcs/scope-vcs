use crate::support::*;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use std::{
    io::Write,
    process::Stdio,
    sync::{Arc, Mutex},
};

#[test]
fn the_git_credential_helper_rotates_a_due_token_before_handing_it_to_git() {
    let proposed = Arc::new(Mutex::new(None::<String>));
    let server = TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get(|headers: HeaderMap| async move {
                    let presented = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let mut status = session_response("usr_test", "owner", "owner@example.test");
                    status["token_rotation_due"] = (presented == "Bearer test-token").into();
                    Json(status)
                }),
            )
            .route(
                "/v1/cli/session/rotation",
                post({
                    let proposed = Arc::clone(&proposed);
                    move |Json(request): Json<scope_api_contract::CliSessionRotationRequest>| {
                        *proposed.lock().unwrap() = Some(request.session_token);
                        async { StatusCode::NO_CONTENT }
                    }
                }),
            ),
    );
    let host = server.api_url.trim_start_matches("http://").to_string();
    let dir = TempDir::new("git-credential-rotation");
    let mut child = server
        .command(dir.path())
        .args(["git-credential", "get"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "protocol=http\nhost={host}\npath=git/private/owner/repo\n\n"
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let proposed = proposed
        .lock()
        .unwrap()
        .clone()
        .expect("the due token was rotated");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout
            .lines()
            .any(|line| line == format!("password={proposed}")),
        "{stdout}"
    );
}
