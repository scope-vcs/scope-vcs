use crate::support::*;
use axum::{Json, Router, http::StatusCode, routing::get};
use scope_api_contract::routes;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[test]
fn home_preview_keeps_the_draft_local_and_writes_only_the_selected_version_and_target() {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let captured = writes.clone();
    let server = TestServer::new(
        Router::new()
            .route(
                routes::CLI_SESSION,
                get(async || Json(session_response("user", "owner", "owner@example.test"))),
            )
            .route(
                &routes::repo_home("owner", "repo", "personal"),
                get(async || Json(json!({"version": 2, "html": "<p>Private notes</p>"}))),
            )
            .route(
                &routes::repo_home("owner", "repo", "repository"),
                get(async || Json(json!({"version": 7, "html": null}))).put(
                    move |Json(body): Json<Value>| async move {
                        captured.lock().unwrap().push(body);
                        StatusCode::CONFLICT
                    },
                ),
            ),
    );
    let temp = TempDir::new("home");
    let index = "<p>Local draft</p>";
    fs::write(temp.path().join("index.html"), index).unwrap();
    fs::write(temp.path().join("unrelated.html"), "private notes").unwrap();
    let command = |args: &[&str]| {
        let mut command = server.command(temp.path());
        command
            .env("SCOPE_APP_ORIGIN", "https://scope.example")
            .args([
                "--non-interactive",
                "--json",
                "--repo",
                "owner/repo",
                "home",
            ])
            .args(args);
        command
    };
    let preview = scope_json(&mut command(&["preview", "."]));
    assert_eq!(preview["result"]["response"]["version"], 2);
    assert_eq!(
        preview["result"]["response"]["url"],
        "https://scope.example/owner/repo?preview=home"
    );
    assert!(!preview.to_string().contains("Local draft"));
    let omitted = scope_json_error(&mut command(&["clear", "--expected-version", "2"]));
    assert_eq!(omitted["code"], "bad_request");
    assert!(writes.lock().unwrap().is_empty());

    let error = scope_json_error(&mut command(&[
        "publish",
        ".",
        "--repository",
        "--expected-version",
        "6",
    ]));
    assert_eq!(error["code"], "conflict");
    assert_eq!(
        *writes.lock().unwrap(),
        [json!({"expected_version": 6, "html": index})]
    );
}
