use crate::support::*;
use axum::{Json, Router, routing::get};
use scope_cli::repo_config::{
    load_worktree_scope_repo_config, load_worktree_scope_repo_config_base_hash, repo_config_path,
};
use serde_json::{Value, json};
use std::fs;

#[test]
fn pull_adopts_the_advertised_git_origin_and_a_failed_fetch_keeps_local_state() {
    let dir = TempDir::new("pull-visibility-recovery");
    create_repo_with_head(dir.path());
    let server = TestServer::with_url(|api_url| {
        let advertised = format!("{api_url}/git/public/owner/repo");
        Router::new()
            .route(
                "/v1/session",
                get(|| async {
                    Json(session_response(
                        "user_test",
                        "reader",
                        "reader@example.test",
                    ))
                }),
            )
            .route(
                "/v1/repos/owner/repo",
                get(move || async move {
                    Json(repository_response(json!({ "git_remote_url": advertised })))
                }),
            )
    });
    let retired_git_origin = "http://127.0.0.1:9";
    run_git(
        dir.path(),
        [
            "remote",
            "add",
            "scope",
            &format!("{retired_git_origin}/git/public/owner/repo"),
        ],
    );
    run_git(
        dir.path(),
        [
            "remote",
            "add",
            "elsewhere",
            &format!("{retired_git_origin}/git/private/owner/other"),
        ],
    );
    run_git(
        dir.path(),
        [
            "remote",
            "set-url",
            "--push",
            "elsewhere",
            &format!("{retired_git_origin}/git/private/owner/other"),
        ],
    );
    run_git(
        dir.path(),
        [
            "remote",
            "set-url",
            "--add",
            "--push",
            "elsewhere",
            &format!("{retired_git_origin}/git/public/owner/other"),
        ],
    );
    run_git(
        dir.path(),
        [
            "remote",
            "set-url",
            "--add",
            "--push",
            "elsewhere",
            "https://mirror.example/owner/other.git",
        ],
    );
    run_git(
        dir.path(),
        ["config", "scope.gitOrigin", retired_git_origin],
    );
    let original_head = git_stdout(dir.path(), ["rev-parse", "HEAD"]);
    let config_path = repo_config_path(dir.path()).unwrap();

    let first = failed_pull(&server, dir.path());
    assert_eq!(first["recovery"]["visibility_setup"], "created");
    assert_eq!(first["recovery"]["operation"], "pull");
    assert!(
        first["recovery"]["recovery"]
            .as_str()
            .unwrap()
            .contains("rerun scope pull")
    );
    let config = load_worktree_scope_repo_config(dir.path()).unwrap();
    let original_base = load_worktree_scope_repo_config_base_hash(dir.path()).unwrap();
    assert_eq!(git_stdout(dir.path(), ["rev-parse", "HEAD"]), original_head);

    fs::remove_file(config_path.parent().unwrap().join("repo-state.json")).unwrap();
    let recovered = failed_pull(&server, dir.path());
    assert_eq!(recovered["recovery"]["visibility_setup"], "base_recovered");
    assert_eq!(recovered["error"]["code"], first["error"]["code"]);
    assert_eq!(load_worktree_scope_repo_config(dir.path()).unwrap(), config);
    assert_eq!(
        load_worktree_scope_repo_config_base_hash(dir.path()).unwrap(),
        original_base
    );

    let retry = failed_pull(&server, dir.path());
    assert!(retry["recovery"].is_null());
    assert_eq!(retry["error"]["code"], first["error"]["code"]);
    assert_eq!(git_stdout(dir.path(), ["rev-parse", "HEAD"]), original_head);
    assert_eq!(
        git_stdout(dir.path(), ["remote", "get-url", "scope"]),
        format!("{}/git/public/owner/repo", server.api_url)
    );
    assert_eq!(
        git_stdout(dir.path(), ["remote", "get-url", "elsewhere"]),
        format!("{}/git/private/owner/other", server.api_url)
    );
    assert_eq!(
        git_stdout(
            dir.path(),
            ["config", "--get-all", "remote.elsewhere.pushurl"]
        ),
        format!(
            "{0}/git/private/owner/other\n{0}/git/public/owner/other\nhttps://mirror.example/owner/other.git",
            server.api_url
        )
    );
    assert_eq!(
        git_stdout(dir.path(), ["config", "scope.gitOrigin"]),
        server.api_url
    );
}

fn failed_pull(server: &TestServer, cwd: &std::path::Path) -> Value {
    let output = server
        .command(cwd)
        .args(["--json", "pull", "--remote", "scope"])
        .output()
        .unwrap();
    assert_failure(&output, "scope pull with unavailable Git endpoint");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    serde_json::from_str(stderr.lines().last().unwrap()).unwrap()
}
