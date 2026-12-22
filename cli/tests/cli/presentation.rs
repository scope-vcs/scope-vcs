use crate::support::*;
use axum::{Json, Router, http::StatusCode, routing::get};
use scope_api_contract::routes;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[cfg(unix)]
#[test]
fn offline_validation_rejects_a_visual_linked_outside_the_bundle() {
    let temp = TempDir::new("presentation");
    let dir = temp.path().join("bundle");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("index.html"), r#"<scope-visual name="stack"/>"#).unwrap();
    let outside = temp.path().join("notes");
    fs::write(&outside, "private notes").unwrap();
    std::os::unix::fs::symlink(outside, dir.join("stack.html")).unwrap();
    let mut command = scope_command(&dir);
    command.args([
        "--non-interactive",
        "--json",
        "request",
        "presentation",
        "validate",
        ".",
    ]);
    let error = scope_json_error(&mut command);
    assert!(
        error["message"].as_str().unwrap().contains("stack.html"),
        "{error}"
    );
    fs::remove_file(dir.join("stack.html")).unwrap();
    fs::write(dir.join("stack.html"), "<script>draw()</script>").unwrap();
    scope_json(&mut command);
}

#[test]
fn preview_keeps_source_local_and_publish_does_not_refresh_stale_guards() {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let captured = writes.clone();
    let server = TestServer::new(
        Router::new()
            .route(
                routes::CLI_SESSION,
                get(async || Json(session_response("user", "owner", "owner@example.test"))),
            )
            .route(
                &routes::repo("owner", "repo"),
                get(async || Json(repository_response(json!({})))),
            )
            .route(
                &routes::repo_request_presentation("owner", "repo", "req_one"),
                get(async || {
                    Json(json!({"version": 7, "revision_id": "rev_new", "presentation": null}))
                })
                .put(move |Json(body): Json<Value>| async move {
                    captured.lock().unwrap().push(body);
                    StatusCode::CONFLICT
                }),
            ),
    );
    let temp = TempDir::new("presentation");
    let index = r#"<scope-visual name="stack"/>"#;
    let visual = "<script>privateDraft()</script>";
    fs::write(temp.path().join("index.html"), index).unwrap();
    fs::write(temp.path().join("stack.html"), visual).unwrap();
    let command = |action: &str| {
        let mut command = server.command(temp.path());
        command
            .env("SCOPE_APP_ORIGIN", "https://scope.example")
            .args([
                "--non-interactive",
                "--json",
                "--repo",
                "owner/repo",
                "request",
                "presentation",
                action,
                ".",
                "--request",
                "req_one",
            ]);
        command
    };
    let preview = scope_json(&mut command("preview"));
    assert_eq!(
        preview["result"]["response"]["url"],
        "https://scope.example/owner/repo/requests/req_one?preview=presentation"
    );
    assert!(!preview.to_string().contains("privateDraft"));
    assert!(writes.lock().unwrap().is_empty());
    let error = scope_json_error(command("publish").args([
        "--expected-version",
        "6",
        "--expected-revision",
        "rev_old",
    ]));
    assert_eq!(error["code"], "conflict");
    assert_eq!(
        *writes.lock().unwrap(),
        [json!({
            "expected_version": 6, "expected_revision_id": "rev_old",
            "presentation": {"html": index, "visuals": {"stack": visual}}
        })]
    );
}
