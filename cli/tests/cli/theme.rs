use crate::support::*;
use axum::{Json, Router, http::StatusCode, routing::get};
use scope_api_contract::routes;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[test]
fn theme_set_edits_only_the_saved_override_and_never_retries_a_stale_write() {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let captured = writes.clone();
    let account = "{ \"typography\": { \"mono\": \"System\" } }\n";
    let server = TestServer::new(
        Router::new()
            .route(
                routes::CLI_SESSION,
                get(async || Json(session_response("user", "owner", "owner@example.test"))),
            )
            .route(
                routes::ACCOUNT_THEME,
                get(async move || Json(json!({"version": 2, "theme": account}))),
            )
            .route(
                &routes::repo_theme("owner", "repo", "repository"),
                get(async || Json(json!({"version": 7, "theme": r#"{"density":"compact","motion":"reduced"}"#}))),
            )
            .route(
                &routes::repo_theme("owner", "repo", "personal"),
                get(async || Json(json!({"version": 9, "theme": r#"{"density":"spacious","geometry":{"radius":4}}"#})))
                    .put(move |Json(body): Json<Value>| async move {
                        captured.lock().unwrap().push(body);
                        StatusCode::CONFLICT
                    }),
            ),
    );
    let temp = TempDir::new("theme");
    let command = |args: &[&str]| {
        let mut command = server.command(temp.path());
        command
            .args(["--non-interactive", "--json", "theme"])
            .args(args);
        command
    };
    let export = command(&["export"]).output().unwrap();
    assert_success(&export, "export account theme");
    assert_eq!(export.stdout, account.as_bytes());

    let in_repo = |args: &[&str]| {
        let mut cmd = command(args);
        cmd.args(["--repo", "owner/repo", "--personal"]);
        cmd
    };
    let shown = scope_json(&mut in_repo(&["show", "--resolved"]));
    let resolved = &shown["result"]["response"]["resolved"];
    assert_eq!(resolved["typography"]["mono"], "System");
    assert_eq!(resolved["motion"], "reduced");
    assert_eq!(resolved["density"], "spacious");

    let error = scope_json_error(&mut in_repo(&["set", "geometry.shadows", "false"]));
    assert_eq!(error["code"], "conflict");
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["expected_version"], 9);
    assert_eq!(
        serde_json::from_str::<Value>(writes[0]["theme"].as_str().unwrap()).unwrap(),
        json!({"density": "spacious", "geometry": {"radius": 4, "shadows": false}})
    );
}

#[test]
fn theme_preview_keeps_files_local_and_requires_a_target_before_publication() {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let captured = writes.clone();
    let server = TestServer::new(
        Router::new()
            .route(
                routes::CLI_SESSION,
                get(async || Json(session_response("user", "owner", "owner@example.test"))),
            )
            .route(
                routes::ACCOUNT_THEME,
                get(async || Json(json!({"version": 1, "theme": null}))),
            )
            .route(
                &routes::repo_theme("owner", "repo", "repository"),
                get(async || Json(json!({"version": 7, "theme": null}))).put(
                    move |Json(body): Json<Value>| async move {
                        captured.lock().unwrap().push(body.clone());
                        Json(json!({"version": 8, "theme": body["theme"]}))
                    },
                ),
            ),
    );
    let temp = TempDir::new("theme-preview");
    let draft = r#"{"name":"Private draft"}"#;
    fs::write(temp.path().join("theme.json"), draft).unwrap();
    let command = |args: &[&str]| {
        let mut command = server.command(temp.path());
        command
            .env("SCOPE_APP_ORIGIN", "https://scope.example")
            .args([
                "--non-interactive",
                "--json",
                "--repo",
                "owner/repo",
                "theme",
            ])
            .args(args);
        command
    };
    let account = scope_json(&mut command(&["preview", "theme.json", "--account"]));
    assert_eq!(
        account["result"]["response"]["url"],
        "https://scope.example/settings?themePreview=account"
    );
    let preview = scope_json(&mut command(&["preview", "theme.json", "--repository"]));
    assert_eq!(preview["result"]["response"]["version"], 7);
    assert_eq!(
        preview["result"]["response"]["url"],
        "https://scope.example/owner/repo/settings?section=appearance&themePreview=repository"
    );
    assert!(!preview.to_string().contains("Private draft"));
    let omitted = scope_json_error(&mut command(&["clear", "--expected-version", "1"]));
    assert_eq!(omitted["code"], "bad_request");
    assert!(writes.lock().unwrap().is_empty());

    scope_json(&mut command(&[
        "publish",
        "theme.json",
        "--repository",
        "--expected-version",
        "7",
    ]));
    scope_json(&mut command(&[
        "clear",
        "--repository",
        "--expected-version",
        "8",
    ]));
    assert_eq!(
        *writes.lock().unwrap(),
        [
            json!({"expected_version":7, "theme":draft}),
            json!({"expected_version":8, "theme":null})
        ]
    );
}
