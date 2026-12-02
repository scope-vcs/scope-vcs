use scope_cli::clone::{RepoSpec, parse_repo_spec};

#[test]
fn parse_repo_spec_accepts_owner_and_repo() {
    assert_eq!(
        parse_repo_spec(" adam/scope-vcs ").unwrap(),
        RepoSpec {
            owner: "adam".to_string(),
            repo: "scope-vcs".to_string(),
        }
    );
}

#[test]
fn parse_repo_spec_rejects_urls_and_partial_specs() {
    for repository in [
        "",
        "adam",
        "adam/",
        "/scope-vcs",
        "adam/scope-vcs/extra",
        "https://scopevcs.com/git/adam/scope-vcs",
    ] {
        assert!(parse_repo_spec(repository).is_err(), "{repository}");
    }
}

#[test]
fn clone_without_auth_returns_authentication_json() {
    let dir = crate::support::TempDir::new("clone-auth");
    let output = crate::support::scope_command(dir.path())
        .args(["--json", "clone", "adam/repo"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let value: serde_json::Value = serde_json::from_str(
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value["code"], "unauthorized");
    assert!(value["message"].as_str().unwrap().contains("scope login"));
}

#[test]
fn clone_rejects_malformed_view_ids_before_contacting_scope() {
    let dir = crate::support::TempDir::new("clone-view-id");
    let output = crate::support::scope_command(dir.path())
        .args(["clone", "adam/repo", "--view", "Agent"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--view"));
}

#[test]
fn clone_json_keeps_git_output_off_stdout() {
    use axum::{Json, Router, routing::get};
    let source = crate::support::TempDir::new("clone-json-source");
    crate::support::create_repo_with_head(source.path());
    let destination = crate::support::TempDir::new("clone-json-destination");
    let checkout = destination.path().join("checkout");
    let remote_url = format!("file://{}", source.path().display());
    let response = crate::support::repository_response(serde_json::json!({
        "id": "repo_test", "owner_handle": "adam", "name": "sample", "git_remote_url": remote_url
    }));
    let app = Router::new()
        .route(
            "/v1/cli/session",
            get(|| async {
                Json(crate::support::session_response(
                    "usr_test",
                    "adam",
                    "adam@example.test",
                ))
            }),
        )
        .route(
            "/v1/repos/adam/sample",
            get(move || {
                let response = response.clone();
                async { Json(response) }
            }),
        );
    let server = crate::support::TestServer::new(app);
    let output = server
        .command(destination.path())
        .args(["--json", "clone", "adam/sample"])
        .arg(&checkout)
        .output()
        .unwrap();
    drop(server);
    assert!(
        output.status.success(),
        "scope clone --json: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["command"], "clone");
    assert_eq!(value["result"]["repository"], "adam/sample");
    assert_eq!(value["result"]["configured"], true);
    assert!(checkout.join("README.md").is_file());
    assert!(
        scope_cli::repo_config::repo_config_path(&checkout)
            .unwrap()
            .is_file()
    );
}
