#[path = "request_workflows/navigation.rs"]
mod navigation;
#[cfg(unix)]
#[path = "request_workflows/pull.rs"]
mod pull;
#[cfg(unix)]
#[path = "request_workflows/recovery.rs"]
mod recovery;
#[cfg(unix)]
#[path = "request_workflows/restack.rs"]
mod restack;
#[cfg(unix)]
#[path = "request_workflows/rewrites.rs"]
mod rewrites;
#[cfg(unix)]
#[path = "request_workflows/stacks.rs"]
mod stacks;

use crate::support::*;
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

#[test]
fn request_auto_merge_saves_exact_revision_and_returns_a_pending_receipt() {
    let dir = TempDir::new("request-auto-merge");
    let server = FixtureServer::start();
    let output = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "merge",
            "--request",
            "req_one",
            "--auto",
            "--yes",
        ])
        .output()
        .unwrap();
    let value = success(output);
    assert_eq!(value["command"], "request.merge.auto");
    assert_eq!(value["result"]["response"]["intent"]["status"], "Active");
    let seen = server.seen.lock().unwrap();
    let post = seen
        .iter()
        .find(|entry| entry.starts_with("POST /v1/repos/owner/repo/requests/req_one/auto-merge"))
        .unwrap();
    assert!(
        post.contains("\"expected_revision_id\":\"rev_current\""),
        "{post}"
    );
    assert!(
        post.contains(&format!("\"expected_head_oid\":\"{OID}\"")),
        "{post}"
    );
    drop(seen);

    let output = server
        .command(dir.path())
        .args([
            "--repo",
            "owner/repo",
            "request",
            "merge",
            "--request",
            "req_one",
            "--auto",
            "--yes",
        ])
        .output()
        .unwrap();
    assert_success(&output, "schedule auto-merge receipt");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Auto-merge enabled"), "{stdout}");
    assert!(stdout.contains("has not merged yet"), "{stdout}");
}

#[test]
fn request_show_and_cancel_auto_merge_use_the_active_server_intent() {
    let dir = TempDir::new("request-cancel-auto-merge");
    let server = FixtureServer::start();
    *server.auto_merge.lock().unwrap() = auto_merge_response(Some("Active"));

    let shown = server
        .command(dir.path())
        .args([
            "--repo",
            "owner/repo",
            "request",
            "show",
            "--request",
            "req_one",
        ])
        .output()
        .unwrap();
    assert_success(&shown, "show request auto-merge");
    let stdout = String::from_utf8(shown.stdout).unwrap();
    assert!(stdout.contains("auto-merge: Active"), "{stdout}");
    assert!(stdout.contains("authorized by @owner"), "{stdout}");
    assert!(stdout.contains("head aaaaaaa"), "{stdout}");
    assert!(stdout.contains("CI has not finished"), "{stdout}");

    let canceled = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "merge",
            "--request",
            "req_one",
            "--cancel-auto",
            "--yes",
        ])
        .output()
        .unwrap();
    let value = success(canceled);
    assert_eq!(value["command"], "request.merge.cancel-auto");
    assert_eq!(value["result"]["response"]["intent"]["status"], "Cancelled");
    let seen = server.seen.lock().unwrap();
    let delete = seen
        .iter()
        .find(|entry| entry.starts_with("DELETE /v1/repos/owner/repo/requests/req_one/auto-merge"))
        .unwrap();
    assert!(
        delete.contains("\"expected_intent_id\":\"ami_one\""),
        "{delete}"
    );
}

#[test]
fn invalid_request_audience_fails_before_git_fetch() {
    let dir = TempDir::new("request-invalid-audience");
    create_repo_with_head(dir.path());
    let server = FixtureServer::start();
    let remote = format!("{}/git/public/owner/repo", server.server.api_url);
    run_git(dir.path(), ["remote", "add", "scope", &remote]);
    let trace_dir = TempDir::new("request-invalid-audience-trace");
    let trace = trace_dir.path().join("git-trace.log");

    let output = server
        .command(dir.path())
        .env("GIT_TRACE", &trace)
        .args([
            "--json",
            "request",
            "start",
            "private-change",
            "--remote",
            "scope",
            "--view",
            "private",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let error: scope_api_contract::ErrorResponse = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(
        error.message,
        "public contributors can only create requests in the Public view"
    );
    let git_trace = fs::read_to_string(trace).unwrap();
    assert!(
        !git_trace.lines().any(|line| line.contains(" fetch ")),
        "{git_trace}"
    );
    assert!(
        !server
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == "POST request")
    );
}

#[cfg(unix)]
#[test]
fn start_for_a_request_attaches_only_after_the_current_branch_passes_its_local_checks() {
    let dir = TempDir::new("request-for-preflight");
    create_repo_with_head(dir.path());
    let bare = TempDir::new("request-for-preflight-bare");
    run_git(bare.path(), ["init", "--bare"]);
    run_git(
        dir.path(),
        [
            "push",
            bare.path().to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    let server = FixtureServer::start();
    let transport = BareRepoTransport::new(&server, dir.path(), bare.path());

    let output = transport
        .command(&server, dir.path())
        .args([
            "--json",
            "request",
            "start",
            "fix-one-change",
            "--for",
            "req_one",
            "--current-branch",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let error: scope_api_contract::ErrorResponse = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(
        error.message,
        "main cannot become a request branch; switch to the branch that holds the work"
    );
    assert!(
        !server
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|event| event == "POST change")
    );
}

#[test]
fn request_diff_uses_server_revision_and_path_with_no_local_private_data() {
    let dir = TempDir::new("request-diff");
    create_repo_with_head(dir.path());
    fs::write(dir.path().join("private.txt"), "LOCAL PRIVATE SENTINEL").unwrap();
    let server = FixtureServer::start();
    let output = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "diff",
            "--request",
            "req_one",
            "--revision",
            "rev_old",
            "--comparison",
            "commit",
            "--commit",
            OID,
            "--path",
            "space name.txt",
        ])
        .output()
        .unwrap();
    let value = success(output);
    assert_eq!(
        value["result"]["revisions"]["review_revision_id"],
        "rev_old"
    );
    assert_eq!(
        value["result"]["files"][0]["diff"]["new_content"]["text"],
        "server-visible\n"
    );
    assert!(!value.to_string().contains("LOCAL PRIVATE SENTINEL"));
    let seen = server.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|uri| uri.contains("revision=rev_old") && uri.contains(OID)),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|uri| uri.contains("/changes/rev_old/commits/")
                && uri.contains("path=space+name.txt")),
        "{seen:?}"
    );
}

#[test]
fn request_diff_defaults_to_the_server_pinned_layer_manifest() {
    let dir = TempDir::new("request-layer-diff");
    let parent_head = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let child_head = "cccccccccccccccccccccccccccccccccccccccc";
    let mut detail = request();
    detail["change"]["base"] = json!({"kind":"request","request_id":"req_parent","revision_id":"rev_parent","head_oid":parent_head});
    detail["change"]["head_oid"] = child_head.into();
    let server = FixtureServer::with_request(detail);
    let value = success(
        server
            .command(dir.path())
            .args([
                "--json",
                "--repo",
                "owner/repo",
                "request",
                "diff",
                "--request",
                "req_one",
            ])
            .output()
            .unwrap(),
    );
    let comparison = &value["result"]["revisions"]["comparison"];
    assert_eq!(comparison["mode"], "request");
    assert_eq!(comparison["base_oid"], parent_head);
    assert_eq!(comparison["head_oid"], child_head);
    assert_eq!(value["result"]["files"].as_array().unwrap().len(), 1);
    assert_eq!(value["result"]["files"][0]["commit_oid"], child_head);
    assert_eq!(
        value["result"]["files"][0]["diff"]["new_content"]["text"],
        "server-layer\n"
    );
    let seen = server.seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|uri| uri.ends_with("changes?comparison=request")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|uri| uri.contains("/changes/rev_old/file-diff?")
                && uri.contains("comparison=request")),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|uri| uri.contains("/commits/")),
        "{seen:?}"
    );
}

#[test]
fn request_diff_stat_reads_line_counts_from_the_file_list_without_fetching_contents() {
    let dir = TempDir::new("request-diff-stat");
    let server = FixtureServer::start();
    let human_diff = |extra: &[&str]| {
        let output = server
            .command(dir.path())
            .args([
                "--repo",
                "owner/repo",
                "request",
                "diff",
                "--request",
                "req_one",
            ])
            .args(extra)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    let stat = human_diff(&["--stat"]);
    assert!(
        stat.ends_with(
            "Request req_one, revision rev_old (request)\n space name.txt | +1 -1\n 1 file changed, +1 -1\n"
        ),
        "{stat}"
    );
    assert!(
        !server
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|uri| uri.contains("file-diff")),
        "{:?}",
        server.seen.lock().unwrap()
    );

    let full = human_diff(&[]);
    assert!(full.contains("+server-layer\n"), "{full}");
    assert!(full.ends_with("\n 1 file changed, +1 -1\n"), "{full}");
}

#[test]
fn request_diff_rejects_a_commit_absent_from_visible_revision_inspection() {
    let dir = TempDir::new("request-absent-commit");
    let server = FixtureServer::start();
    let output = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "diff",
            "--request",
            "req_one",
            "--revision",
            "rev_old",
            "--comparison",
            "commit",
            "--commit",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["code"], "not_found");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("visible revision inspection")
    );
    assert!(
        !server
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|uri| uri.contains("file-diff"))
    );
}

#[test]
fn request_diff_renders_aggregate_comparisons_and_filters_selected_paths() {
    let dir = TempDir::new("request-default-diff");
    for (mode, path) in [
        (None, None),
        (Some("push"), None),
        (Some("push"), Some("/space name.txt")),
        (Some("request"), Some("/unselected.txt")),
    ] {
        let server = FixtureServer::start();
        let mut command = server.command(dir.path());
        command.args([
            "--repo",
            "owner/repo",
            "request",
            "diff",
            "--request",
            "req_one",
        ]);
        if let Some(mode) = mode {
            command.args(["--comparison", mode]);
        }
        if let Some(path) = path {
            command.args(["--revision", "rev_old", "--path", path]);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        if path == Some("/unselected.txt") {
            assert!(!stdout.contains("diff --git"), "{stdout}");
            assert!(
                !server
                    .seen
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|uri| uri.contains("file-diff"))
            );
            continue;
        }
        assert!(stdout.contains("-old\n+server-layer"), "{stdout}");
        assert_eq!(stdout.matches("diff --git").count(), 1, "{stdout}");
        assert!(!stdout.contains("unselected-public"), "{stdout}");
        let expected = mode.unwrap_or("request");
        let seen = server.seen.lock().unwrap();
        assert!(
            seen.iter()
                .any(|uri| uri.contains("/changes/rev_old/file-diff?")
                    && uri.contains(&format!("comparison={expected}"))),
            "{seen:?}"
        );
    }
}

#[test]
fn request_ci_reads_the_server_evaluation_for_the_head() {
    let dir = TempDir::new("request-ci");
    let server = FixtureServer::start();
    let output = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "ci",
            "--request",
            "req_one",
        ])
        .output()
        .unwrap();
    let result = success(output);
    assert_eq!(result["command"], "request.ci");
    assert_eq!(result["result"]["checks"]["head_oid"], OID);
    assert_eq!(result["result"]["checks"]["state"], "awaiting-approval");
    assert_eq!(
        result["result"]["checks"]["checks"][0]["run_id"],
        Value::Null
    );
    assert_eq!(
        result["result"]["checks"]["mergeability"]["status"],
        "ChecksAwaitingApproval"
    );
    let seen = server.seen.lock().unwrap();
    assert_eq!(
        seen.iter()
            .filter(|uri| uri.contains("/requests/req_one/checks"))
            .count(),
        1,
        "{seen:?}"
    );
}

#[test]
fn approving_request_ci_starts_it_and_prints_the_refreshed_evaluation() {
    let dir = TempDir::new("request-checks-approve");
    let server = FixtureServer::start();
    let output = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "ci",
            "--request",
            "req_one",
            "--approve",
        ])
        .output()
        .unwrap();
    let result = success(output);
    assert_eq!(result["command"], "request.ci");
    assert_eq!(result["result"]["checks"]["state"], "started");
    assert_eq!(result["result"]["checks"]["checks"][0]["status"], "queued");
    assert_eq!(result["result"]["checks"]["can_approve"], false);
    let seen = server.seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|uri| uri.contains("/requests/req_one/checks/approve")),
        "{seen:?}"
    );
}

#[test]
fn dirty_request_checkout_fails_before_authentication_or_api_calls() {
    let dir = TempDir::new("request-checkout-dirty");
    create_repo_with_head(dir.path());
    fs::write(dir.path().join("README.md"), "keep my changes\n").unwrap();
    let output = scope_command(dir.path())
        .args(["--json", "request", "checkout", "--request", "req_one"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("commit or stash local changes"),
        "{combined}"
    );
    assert!(!combined.contains("scope login"), "{combined}");
    assert_eq!(
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
        "keep my changes\n"
    );
}

#[test]
fn request_edit_finds_a_request_by_its_handle_and_reads_description_stdin_outside_checkout() {
    use std::io::Write;
    let dir = TempDir::new("request-description");
    let server = FixtureServer::start();
    let mut child = server
        .command(dir.path())
        .args([
            "--json",
            "--repo",
            "owner/repo",
            "request",
            "edit",
            "--request",
            "gh-142",
            "--description-file",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"first\n\nsecond\\n\n")
        .unwrap();
    let result = success(child.wait_with_output().unwrap());
    assert!(result["result"].get("attachments").is_none());
    assert_eq!(
        server.edited.lock().unwrap()["description_markdown"],
        "first\n\nsecond\\n\n"
    );
}

#[test]
fn request_edit_changes_what_a_request_resolves_last_and_says_what_was_saved_when_that_fails() {
    let dir = TempDir::new("request-edit-links");
    let server = FixtureServer::start();
    let edit = |flags: [&str; 4]| {
        server
            .command(dir.path())
            .args(["--json", "--repo", "owner/repo", "request", "edit"])
            .args(["--request", "gh-142"])
            .args(flags)
            .output()
            .unwrap()
    };
    let links_sent = || {
        let seen = server.seen.lock().unwrap();
        seen.iter()
            .filter(|call| call.starts_with("POST links"))
            .count()
    };

    let refused = edit(["--title", "refused", "--resolves", "gh-7"]);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(links_sent(), 0);

    let partial = edit(["--title", "Renamed", "--resolves", "gh-404"]);
    assert_eq!(partial.status.code(), Some(5));
    let stderr = String::from_utf8(partial.stderr).unwrap();
    let error: Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
    assert_eq!(server.edited.lock().unwrap()["title"], "Renamed");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("were saved") && message.contains("the request you named was not found"),
        "{message}"
    );
    assert_eq!(error["recovery"]["failed_step"], "edit_links");
    assert_eq!(
        error["recovery"]["retry_command"],
        json!([
            "scope",
            "--repo",
            "owner/repo",
            "request",
            "edit",
            "--request",
            "req_one",
            "--resolves",
            "gh-404"
        ])
    );

    success(edit(["--title", "Renamed", "--resolves", "gh-7"]));
    assert_eq!(links_sent(), 2);
}

const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn success(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

struct FixtureServer {
    server: TestServer,
    seen: Arc<Mutex<Vec<String>>>,
    edited: Arc<Mutex<Value>>,
    auto_merge: Arc<Mutex<Value>>,
}

impl FixtureServer {
    fn start() -> Self {
        Self::with_request(request())
    }

    fn with_request(detail: Value) -> Self {
        Self::with_request_states(detail.clone(), detail)
    }

    fn with_request_states(start_detail: Value, show_detail: Value) -> Self {
        Self::with_navigation(
            start_detail,
            show_detail,
            json!({"parent":null,"ancestors":[],"ancestors_unavailable":false,"children":{"requests":[],"next_cursor":null}}),
        )
    }

    fn with_navigation(start_detail: Value, show_detail: Value, navigation: Value) -> Self {
        let revision_base = show_detail["change"]["base"].clone();
        let comparison_base = if revision_base["kind"] == "request" {
            revision_base["head_oid"].clone()
        } else {
            revision_base["review_base_oid"].clone()
        };
        let comparison_head = show_detail["change"]["head_oid"].clone();
        let repo = repository();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let inspected = seen.clone();
        let edited = Arc::new(Mutex::new(Value::Null));
        let captured = edited.clone();
        let revisions_seen = inspected.clone();
        let started = inspected.clone();
        let checks_seen = inspected.clone();
        let approval_seen = inspected.clone();
        let auto_merge = Arc::new(Mutex::new(auto_merge_response(None)));
        let auto_merge_get = auto_merge.clone();
        let auto_merge_post = auto_merge.clone();
        let auto_merge_delete = auto_merge.clone();
        let auto_merge_seen_get = inspected.clone();
        let auto_merge_seen_post = inspected.clone();
        let auto_merge_seen_delete = inspected.clone();
        let aggregate_seen = inspected.clone();
        let attached_seen = inspected.clone();
        let attached_detail = start_detail.clone();
        let links_seen = inspected.clone();
        let linked_detail = show_detail.clone();
        let app = Router::new()
                    .route("/v1/cli/session", get(|| async { Json(crate::support::session_response("usr_test", "owner", "test@example.test")) }))
                    .route("/v1/repos/owner/repo", get(move |headers: axum::http::HeaderMap| {
                        let mut repo = repo.clone();
                        async move {
                            let host = headers[axum::http::header::HOST].to_str().unwrap();
                            repo["git_remote_url"] = format!("http://{host}/git/public/owner/repo").into();
                            Json(repo)
                        }
                    }))
                    .route("/v1/repos/owner/repo/requests/req_one/change", post(move || {
                        let seen = attached_seen.clone();
                        let detail = attached_detail.clone();
                        async move {
                            seen.lock().unwrap().push("POST change".to_string());
                            Json(json!({ "request": detail }))
                        }
                    }))
                    .route("/v1/repos/owner/repo/requests/req_one/checks", get(move |OriginalUri(uri): OriginalUri| {
                        let seen = checks_seen.clone();
                        async move {
                            seen.lock().unwrap().push(uri.to_string());
                            Json(checks_evaluation("awaiting-approval", None))
                        }
                    }))
                    .route("/v1/repos/owner/repo/requests/req_one/checks/approve", post(move |OriginalUri(uri): OriginalUri| {
                        let seen = approval_seen.clone();
                        async move {
                            seen.lock().unwrap().push(uri.to_string());
                            Json(checks_evaluation("started", Some("queued")))
                        }
                    }))
                    .route("/v1/repos/owner/repo/requests/req_one/auto-merge", get(move |OriginalUri(uri): OriginalUri| {
                        let state = auto_merge_get.clone();
                        let seen = auto_merge_seen_get.clone();
                        async move {
                            seen.lock().unwrap().push(format!("GET {}", uri));
                            Json(state.lock().unwrap().clone())
                        }
                    }).post(move |OriginalUri(uri): OriginalUri, Json(body): Json<Value>| {
                        let state = auto_merge_post.clone();
                        let seen = auto_merge_seen_post.clone();
                        async move {
                            seen.lock().unwrap().push(format!("POST {} {}", uri, body));
                            let response = auto_merge_response(Some("Active"));
                            *state.lock().unwrap() = response.clone();
                            Json(response)
                        }
                    }).delete(move |OriginalUri(uri): OriginalUri, Json(body): Json<Value>| {
                        let state = auto_merge_delete.clone();
                        let seen = auto_merge_seen_delete.clone();
                        async move {
                            seen.lock().unwrap().push(format!("DELETE {} {}", uri, body));
                            let response = auto_merge_response(Some("Cancelled"));
                            *state.lock().unwrap() = response.clone();
                            Json(response)
                        }
                    }))
                    .route("/v1/repos/owner/repo/requests", get(|Query(query): Query<HashMap<String,String>>| async move { Json(json!({"requests":([list_item("req_one", "fix-one", "Open"), list_item("req_two", "fix-two", "Closed"), list_item("req_three", "fix-three", "Open")].into_iter().filter(|item| query.get("name").is_none_or(|name| item["change"]["branch_name"] == name.as_str())).collect::<Vec<_>>()), "next_cursor":null})) }).post(move || { let started=started.clone(); let detail=start_detail.clone(); async move { started.lock().unwrap().push("POST request".to_string()); Json(json!({"request":detail})) } }))
                    .route("/v1/repos/owner/repo/requests/{reference}", get(move |Path(reference): Path<String>| { let detail=show_detail.clone(); let navigation=navigation.clone(); async move { if reference == "req_one" || reference == "gh-142" { Ok(Json(json!({"request":detail,"links":{"resolves":[],"resolved_by":[],"close_named":null},"resolution_rollup":{"total":0,"merged":0,"open":0},"stack_navigation":navigation}))) } else { Err(axum::http::StatusCode::NOT_FOUND) } } }).patch(move |Json(body): Json<Value>| { let captured=captured.clone(); async move { if body["title"] == "refused" { return Err(refusal(axum::http::StatusCode::BAD_REQUEST, "title refused")); } *captured.lock().unwrap()=body; Ok(Json(json!({"request":request()}))) } }))
                    .route("/v1/repos/owner/repo/requests/req_one/links", post(move |Json(body): Json<Value>| { let seen=links_seen.clone(); let detail=linked_detail.clone(); async move { seen.lock().unwrap().push(format!("POST links {body}")); if body["resolve"] == json!(["gh-404"]) { return Err(refusal(axum::http::StatusCode::NOT_FOUND, "the request you named was not found")); } Ok(Json(json!({"request":detail,"links":{"resolves":[],"resolved_by":[],"close_named":null},"resolution_rollup":{"total":0,"merged":0,"open":0},"stack_navigation":{"parent":null,"ancestors":[],"ancestors_unavailable":false,"children":{"requests":[],"next_cursor":null}}}))) } }))
                    .route("/v1/repos/owner/repo/requests/req_one/changes", get(move |OriginalUri(uri): OriginalUri, Query(query): Query<HashMap<String,String>>| { let inspected=revisions_seen.clone(); let revision_base=revision_base.clone(); let comparison_base=comparison_base.clone(); let comparison_head=comparison_head.clone(); async move { inspected.lock().unwrap().push(uri.to_string());
                    let mode = query.get("comparison").map(String::as_str).unwrap_or(if query.contains_key("commit") { "commit" } else { "request" });
                    (axum::http::StatusCode::OK, Json(json!({"comparison":if mode == "request" || mode == "push" { json!({"revision_id":"rev_old","mode":mode,"base_oid":comparison_base,"head_oid":comparison_head,"files":[{"path":"space name.txt","kind":"Modified","old_mode":"100644","new_mode":"100644","old_oid":OID,"new_oid":OID,"label":"public","lines":{"kind":"text","additions":1,"deletions":1}}],"inspection":"Complete"}) } else {Value::Null},"review_revision_id":query.get("revision").map(String::as_str).unwrap_or("rev_old"), "revisions":[{"id":"rev_old","base":revision_base,"base_version":1,"position":1,"actor":{"id":"usr_test","handle":"owner"},"old_head_oid":null,"new_head_oid":OID,"commits":[{"oid":OID,"parent_oids":[],"author":"owner","authored_at_unix":1,"message":"Old revision","change_count":1,"files":[{"path":"space name.txt","kind":"Modified","old_mode":"100644","new_mode":"100644","old_oid":OID,"new_oid":OID,"label":"public","lines":{"kind":"text","additions":1,"deletions":1}},{"path":"unselected.txt","kind":"Added","old_mode":null,"new_mode":"100644","old_oid":null,"new_oid":OID,"label":"public","lines":{"kind":"binary"}}],"files_truncated":false}],"inspection":"Complete","created_at_unix":1}],"has_earlier_revisions":false}))) } }))
                    .route("/v1/repos/owner/repo/requests/req_one/changes/rev_old/file-diff", get(move |OriginalUri(uri):OriginalUri| { let seen=aggregate_seen.clone(); async move { seen.lock().unwrap().push(uri.to_string()); Json(json!({"path":"space name.txt","kind":"Modified","old_mode":"100644","new_mode":"100644","old_content":{"kind":"text","text":"old\n"},"new_content":{"kind":"text","text":"server-layer\n"}})) } }))
                    .route("/v1/repos/owner/repo/requests/req_one/changes/rev_old/commits/{commit}/file-diff", get(move |OriginalUri(uri): OriginalUri, Query(query): Query<HashMap<String,String>>| { let inspected=inspected.clone(); async move { inspected.lock().unwrap().push(uri.to_string()); Json(json!({"path":query["path"],"kind":"Modified","old_mode":"100644","new_mode":"100644","old_content":{"kind":"text","text":"old\n"},"new_content":{"kind":"text","text":if query["path"]=="unselected.txt" {"unselected-public\n"} else {"server-visible\n"}}})) } }));
        Self {
            server: TestServer::new(app),
            seen,
            edited,
            auto_merge,
        }
    }
    fn command(&self, cwd: &std::path::Path) -> Command {
        self.server.command(cwd)
    }
}

#[cfg(unix)]
struct BareRepoTransport {
    shim: TempDir,
    public: String,
    private_remote: String,
    file_url: String,
}

#[cfg(unix)]
impl BareRepoTransport {
    fn new(server: &FixtureServer, checkout: &std::path::Path, bare: &std::path::Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let public = format!("{}/git/public/owner/repo", server.server.api_url);
        let private_remote = format!("{}/git/private/owner/repo", server.server.api_url);
        run_git(checkout, ["remote", "add", "scope", &public]);
        run_git(
            checkout,
            ["remote", "set-url", "--push", "scope", &private_remote],
        );
        let shim = TempDir::new("request-git-transport");
        let shim_path = shim.path().join("git");
        fs::write(
            &shim_path,
            r#"#!/bin/bash
args=()
for arg in "$@"; do
  if [[ "$arg" == "$SCOPE_TEST_PUBLIC_URL" || "$arg" == "$SCOPE_TEST_PRIVATE_URL" ]]; then
    args+=("$SCOPE_TEST_FILE_URL")
  else
    args+=("$arg")
  fi
done
exec "$SCOPE_TEST_REAL_GIT" "${args[@]}"
"#,
        )
        .unwrap();
        fs::set_permissions(&shim_path, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            shim,
            public,
            private_remote,
            file_url: reqwest::Url::from_directory_path(bare).unwrap().to_string(),
        }
    }

    fn capture_request_headers(&self) {
        let shim = self.shim.path().join("git");
        let script = fs::read_to_string(&shim).unwrap();
        let capture = r#"for ((i=0; i<${GIT_CONFIG_COUNT:-0}; i++)); do
  key="GIT_CONFIG_VALUE_$i"
  value="${!key}"
  if [[ "$value" == Scope-Request-* ]]; then
    printf '%s\n' "$value" >> "$SCOPE_STACK_HEADERS"
  fi
done
"#;
        fs::write(
            &shim,
            script.replace(
                "exec \"$SCOPE_TEST_REAL_GIT\"",
                &format!("{capture}exec \"$SCOPE_TEST_REAL_GIT\""),
            ),
        )
        .unwrap();
    }

    fn command(&self, server: &FixtureServer, cwd: &std::path::Path) -> Command {
        let existing_path = std::env::var_os("PATH").unwrap();
        let real_git = std::env::split_paths(&existing_path)
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        let test_path = std::env::join_paths(
            std::iter::once(self.shim.path().to_path_buf())
                .chain(std::env::split_paths(&existing_path)),
        )
        .unwrap();
        let mut command = server.command(cwd);
        command
            .env("PATH", test_path)
            .env("SCOPE_TEST_REAL_GIT", real_git)
            .env("SCOPE_TEST_PUBLIC_URL", &self.public)
            .env("SCOPE_TEST_PRIVATE_URL", &self.private_remote)
            .env("SCOPE_TEST_FILE_URL", &self.file_url);
        command
    }
}

fn refusal(
    status: axum::http::StatusCode,
    message: &str,
) -> (
    axum::http::StatusCode,
    Json<scope_api_contract::ErrorResponse>,
) {
    let code = if status == axum::http::StatusCode::NOT_FOUND {
        scope_api_contract::ErrorCode::NotFound
    } else {
        scope_api_contract::ErrorCode::BadRequest
    };
    (
        status,
        Json(scope_api_contract::ErrorResponse::new(code, message)),
    )
}

fn repository() -> Value {
    repository_response(json!({"open_request_count": 2}))
}
fn list_item(id: &str, name: &str, state: &str) -> Value {
    json!({"id":id,"handle":name,"title":name,"change":{"branch_name":name,"base":{"kind":"main","review_base_oid":OID},"base_version":1,"stack_status":"main","stack_depth":1,"main_ancestor_oid":OID,"head_oid":OID,"pushed_at_unix":1},"stack_parent":null,"author_role":"Public","view":"public","state":state,"submitted_at_unix":1,"updated_at_unix":2,"mergeability":{"status":"Draft","current_main_oid":OID,"request_head_oid":OID,"reason":null}})
}
fn request() -> Value {
    let permissions = json!({"can_view_activity":false,"can_open_discussion":false,"can_reply_to_discussion":false,"can_wait_after_reply":false, "can_comment_on_change":false,"can_edit_identity":true,"can_read_change":true,"can_pull_branch":false,"can_push_branch":true,"can_submit":false,"can_start_work":false,"can_release_work":false,"can_attach_change":false,"can_manage_invitees":false,"can_leave_request":false,"can_close":false, "can_reopen":false,"can_merge":false});
    json!({"id":"req_one","handle":"fix-one","title":"Fix one","description_markdown":"","author_user_id":"usr_test","author_role":"Public","view":"public","change":{"branch_name":"fix-one","base":{"kind":"main","review_base_oid":OID},"base_version":1,"stack_status":"main","stack_depth":1,"main_ancestor_oid":OID,"head_oid":OID,"pushed_at_unix":1},"state":"Draft","activity_version":0,"submitted_at_unix":null,"closed_at_unix":null,"closed_by_user_id":null,"merged_at_unix":null,"merged_by_user_id":null,"merged_head_oid":null,"merged_main_oid":null,"created_at_unix":1,"updated_at_unix":2,"invitees":[],"permissions":permissions,"mergeability":{"status":"Draft","current_main_oid":OID,"request_head_oid":OID,"reason":null}})
}

fn auto_merge_response(status: Option<&str>) -> Value {
    json!({
        "request_id": "req_one",
        "revision_id": "rev_current",
        "head_oid": OID,
        "intent": status.map(|status| json!({
            "id": "ami_one",
            "revision_id": "rev_current",
            "head_oid": OID,
            "actor": {"id": "usr_test", "handle": "owner"},
            "status": status,
            "reason": null,
            "created_at_unix": 10,
            "updated_at_unix": 11
        })),
        "waiting_reason": status.filter(|status| *status == "Active").map(|_| "CI has not finished"),
        "can_enable": status.is_none(),
        "can_cancel": status == Some("Active")
    })
}

fn checks_evaluation(state: &str, status: Option<&str>) -> Value {
    let awaiting = state == "awaiting-approval";
    json!({
        "request_id":"req_one","head_oid":OID,"state":state,"message":null,
        "outcome": if awaiting { "awaiting-approval" } else { "pending" },
        "checks":[{"name":"Checks","status":status,"conclusion":null,"details_url":null,"run":null}],
        "can_approve":awaiting,"github_push":null,"changes_github_workflows":false,"private_request_on_public_github":false,"review_bots":[],"review_bots_enforced":false,
        "mergeability":{
            "status": if awaiting { "ChecksAwaitingApproval" } else { "ChecksPending" },
            "current_main_oid":OID,"request_head_oid":OID,
            "reason": if awaiting {
                "CI is waiting for maintainer approval"
            } else {
                "CI has not finished"
            }
        }
    })
}
