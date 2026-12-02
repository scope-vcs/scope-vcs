use crate::support::*;
use scope_cli::repo_config::{repo_config_path, write_worktree_scope_repo_config_with_base};
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ViewId,
};
use serde_json::Value;
use std::{fs, path::Path};

fn fixture() -> (TempDir, RepoConfig) {
    let dir = TempDir::new("visibility");
    create_repo_with_head(dir.path());
    fs::create_dir_all(dir.path().join("docs/private")).unwrap();
    fs::create_dir_all(dir.path().join(".scope/runs")).unwrap();
    fs::write(dir.path().join("docs/guide.md"), "guide").unwrap();
    fs::write(dir.path().join("docs/private/key"), "private").unwrap();
    fs::write(dir.path().join(".scope/runs/check.yml"), "workflow").unwrap();
    let mut config = RepoConfig::with_default_view(ViewId::parse("private").unwrap());
    config.files.rules = vec![
        RepoConfigFileRule {
            path: "/docs/**".to_string(),
            view: ViewId::parse("public").unwrap(),
        },
        RepoConfigFileRule {
            path: "/docs/private/**".to_string(),
            view: ViewId::parse("private").unwrap(),
        },
    ];
    write_worktree_scope_repo_config_with_base(dir.path(), &config).unwrap();
    (dir, config)
}

fn json(cwd: &Path, args: &[&str]) -> Value {
    let output = scope_command(cwd)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "visibility JSON command: {output:?}"
    );
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    document["result"].clone()
}

#[test]
fn show_explain_and_validate_agree_with_domain_and_preserve_local_state() {
    let (dir, _) = fixture();
    let config_path = repo_config_path(dir.path()).unwrap();
    let state_path = config_path.with_file_name("repo-state.json");
    let before_config = fs::read(&config_path).unwrap();
    let before_state = fs::read(&state_path).unwrap();
    let show = json(dir.path(), &["visibility", "show"]);
    let paths = show["paths"].as_array().unwrap();
    for (path, view, rule) in [
        ("/README.md", "private", "inherited default"),
        ("/docs/guide.md", "public", "inherited /docs/**"),
        ("/docs/private/key", "private", "inherited /docs/private/**"),
        ("/.scope/runs/check.yml", "private", "forced private"),
    ] {
        let shown = paths.iter().find(|entry| entry["path"] == path).unwrap();
        assert_eq!(shown["view"], view);
        assert_eq!(shown["rule"], rule);
        let explained = json(dir.path(), &["visibility", "explain", path]);
        assert_eq!(explained["path"], *shown);
    }
    let directory = json(dir.path(), &["visibility", "explain", "docs"]);
    assert_eq!(directory["path"]["mixed"], true);
    assert!(directory["path"].get("view").is_none());
    let validated = json(dir.path(), &["visibility", "validate"]);
    assert_eq!(validated["valid"], true);
    assert_eq!(fs::read(config_path).unwrap(), before_config);
    assert_eq!(fs::read(state_path).unwrap(), before_state);
}

#[test]
fn inspection_and_noninteractive_edit_do_not_initialize_missing_state() {
    let dir = TempDir::new("visibility-missing");
    create_repo_with_head(dir.path());
    for args in [
        vec!["visibility", "show"],
        vec!["visibility", "validate"],
        vec!["visibility", "edit"],
    ] {
        let output = scope_command(dir.path())
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let document: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(document["code"], "bad_request");
        assert!(
            !repo_config_path(dir.path())
                .unwrap()
                .parent()
                .unwrap()
                .exists()
        );
    }
}

#[test]
fn views_appear_by_name_and_removed_view_labels_are_refused() {
    let (dir, mut config) = fixture();
    let agent = ViewId::parse("agent").unwrap();
    let mut definitions = Vec::from(config.views.clone());
    definitions.push(scope_domain::views::ViewDefinition {
        id: agent.clone(),
        name: "Agent".into(),
        includes: scope_domain::views::ViewIncludes::Some(
            [ViewId::parse("public").unwrap()].into(),
        ),
        readers: scope_domain::views::ViewReaders::Assigned,
    });
    config.views = scope_domain::views::Views::new(definitions).unwrap();
    config.files.rules[0].view = agent;
    write_worktree_scope_repo_config_with_base(dir.path(), &config).unwrap();

    let shown = scope_command(dir.path())
        .args(["visibility", "explain", "docs/guide.md"])
        .output()
        .unwrap();
    assert_success(&shown, "scope visibility explain");
    assert!(
        String::from_utf8(shown.stdout)
            .unwrap()
            .starts_with("Agent /docs/guide.md")
    );

    let mut removed = serde_json::to_value(&config).unwrap();
    removed["views"].as_array_mut().unwrap().pop();
    let candidate = dir.path().join("removed-agent.json");
    fs::write(&candidate, removed.to_string()).unwrap();
    let refused = scope_command(dir.path())
        .args(["visibility", "preview", "--config"])
        .arg(&candidate)
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("unknown view agent"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
}

#[test]
fn preview_compares_proposed_policy_without_saving_or_changing_managed_paths() {
    let (dir, mut candidate) = fixture();
    candidate.files.default = ViewId::parse("public").unwrap();
    let candidate_dir = TempDir::new("visibility-proposal");
    let candidate_path = candidate_dir.path().join("repo.json");
    fs::write(&candidate_path, serde_json::to_vec(&candidate).unwrap()).unwrap();
    let config_path = repo_config_path(dir.path()).unwrap();
    let original = fs::read(&config_path).unwrap();
    let result = json(
        dir.path(),
        &[
            "visibility",
            "preview",
            "--config",
            candidate_path.to_str().unwrap(),
        ],
    );
    assert_eq!(result["config_changed"], true);
    assert!(
        result["comparison"]
            .as_str()
            .unwrap()
            .starts_with("offline:")
    );
    let changes = result["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["path"], "/README.md");
    assert_eq!(changes[0]["before_view"], "private");
    assert_eq!(changes[0]["after_view"], "public");
    assert_eq!(fs::read(config_path).unwrap(), original);
}

#[test]
fn validate_reports_invalid_configuration_as_usage_without_rewriting_it() {
    let (dir, _) = fixture();
    let config_path = repo_config_path(dir.path()).unwrap();
    let invalid = b"{\"kind\":\"scope.repo-config\",\"version\":2,\"views\":[{\"id\":\"public\",\"name\":\"Public\",\"includes\":[],\"readers\":\"anyone\"},{\"id\":\"private\",\"name\":\"Private\",\"includes\":\"all\",\"readers\":\"members\"}],\"files\":{\"default\":\"public\",\"rules\":[{\"path\":\"../secret\",\"view\":\"private\"}]}}";
    fs::write(&config_path, invalid).unwrap();
    let output = scope_command(dir.path())
        .args(["--json", "visibility", "validate"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(fs::read(config_path).unwrap(), invalid);
}

#[cfg(unix)]
#[test]
fn show_and_explain_preserve_filename_identity_and_escape_terminal_control_characters() {
    let (dir, _) = fixture();
    let name = " leading -> filename\t\n";
    fs::write(dir.path().join(name), "private").unwrap();
    let result = json(dir.path(), &["visibility", "explain", name]);
    assert_eq!(result["path"]["path"], format!("/{name}"));
    assert_eq!(result["path"]["view"], "private");
    assert_eq!(result["present_in_worktree"], true);
    let output = scope_command(dir.path())
        .args(["visibility", "explain", name])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "visibility text explanation: {output:?}"
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("\\t\\n"), "{text:?}");
    assert_eq!(text.lines().count(), 1);
}

#[test]
fn log_lists_the_visibility_feed_without_a_checkout_and_passes_the_cursor() {
    use axum::{Json, Router, extract::Query, routing::get};
    use std::collections::HashMap;

    let server = TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get(|| async {
                    Json(session_response("user-test", "owner", "owner@example.test"))
                }),
            )
            .route(
                "/v1/repos/owner/repo",
                get(|| async { Json(repository_response(serde_json::json!({}))) }),
            )
            .route(
                "/v1/repos/owner/repo/history",
                get(|Query(query): Query<HashMap<String, String>>| async move {
                    assert_eq!(query.get("feed").unwrap(), "visibility");
                    assert_eq!(query.get("before").unwrap(), "cursor-1");
                    assert!(!query.contains_key("view"));
                    Json(serde_json::json!({
                        "feed": "visibility",
                        "view": "public",
                        "repo_id": "repo-1",
                        "generation": "g1",
                        "head_oid": null,
                        "entries": [{
                            "occurred_at_unix": null,
                            "id": "entry-1",
                            "source_id": "vc_000041",
                            "parent_id": null,
                            "kind": "visibility_change",
                            "author": null,
                            "message": "Made 3 files public",
                            "file_change_count": 3,
                            "visibility_summary": {"entered_count": 3, "left_count": 0}
                        }],
                        "next_cursor": "cursor-2"
                    }))
                }),
            ),
    );
    let dir = TempDir::new("visibility-log");
    let args = [
        "--repo",
        "owner/repo",
        "visibility",
        "log",
        "--before",
        "cursor-1",
    ];

    let output = server.command(dir.path()).args(args).output().unwrap();
    assert_success(&output, "visibility log");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "vc_000041 · Made 3 files public\nMore changes: repeat with --before cursor-2\n"
    );

    let output = server
        .command(dir.path())
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_success(&output, "visibility log --json");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["command"], "visibility.log");
    assert_eq!(document["result"]["view"], "public");
    assert_eq!(document["result"]["entries"][0]["author"], Value::Null);
    assert_eq!(document["result"]["next_cursor"], "cursor-2");
}
