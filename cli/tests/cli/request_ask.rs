use crate::support::*;
use axum::{
    Json, Router,
    extract::OriginalUri,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn ask_creates_an_ask_only_request_that_git_commands_point_at_start_for() {
    let dir = TempDir::new("request-ask");
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let server = ask_server(seen.clone());

    let output = server
        .command(dir.path())
        .args(["--json", "--repo", "owner/repo", "request", "ask"])
        .args(["Add dark mode", "--body", "Follow the system theme."])
        .output()
        .unwrap();
    assert_success(&output, "ask for a change");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["command"], "request.ask");
    assert_eq!(value["result"]["response"]["request"]["handle"], "r-7");
    assert_eq!(
        value["result"]["response"]["request"]["change"],
        Value::Null
    );

    let output = server
        .command(dir.path())
        .args(["--repo", "owner/repo", "request", "ask", "Add dark mode"])
        .output()
        .unwrap();
    assert_success(&output, "ask for a change with human output");
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "Asked r-7 (req_ask) in the Public view — Add dark mode",
            "Next: scope request start add-dark-mode --for r-7",
        ]
    );

    let output = server
        .command(dir.path())
        .args([
            "--repo",
            "owner/repo",
            "request",
            "diff",
            "--request",
            "r-7",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("request r-7 is an ask with no change yet"),
        "{stderr}"
    );
    assert!(
        stderr.contains("`scope request start add-dark-mode --for r-7`"),
        "{stderr}"
    );

    assert_eq!(
        *seen.lock().unwrap(),
        [
            r#"POST {"title":"Add dark mode","text_markdown":"Follow the system theme.","view":null}"#,
            r#"POST {"title":"Add dark mode","text_markdown":"","view":null}"#,
            "GET /v1/repos/owner/repo/requests/r-7",
            "GET /v1/repos/owner/repo/requests/req_ask",
        ]
    );

    let public_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let public_server = ask_server_with_attach(public_seen, false);
    let output = public_server
        .command(dir.path())
        .args(["--repo", "owner/repo", "request", "ask", "Add dark mode"])
        .output()
        .unwrap();
    assert_success(&output, "public ask next step points to resolves");
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "Asked r-7 (req_ask) in the Public view — Add dark mode",
            "Next: scope request start add-dark-mode --resolves r-7",
        ]
    );
}

fn ask_server(seen: Arc<Mutex<Vec<String>>>) -> TestServer {
    ask_server_with_attach(seen, true)
}

fn ask_server_with_attach(seen: Arc<Mutex<Vec<String>>>, can_attach_change: bool) -> TestServer {
    let posted = seen.clone();
    let repo = repository_response(json!({}));
    TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get(|| async { Json(session_response("usr_test", "owner", "test@example.test")) }),
            )
            .route(
                "/v1/repos/owner/repo",
                get(move || {
                    let repo = repo.clone();
                    async move { Json(repo) }
                }),
            )
            .route(
                "/v1/repos/owner/repo/requests/asks",
                post(move |Json(body): Json<Value>| {
                    posted.lock().unwrap().push(format!("POST {body}"));
                    async move { Json(json!({"request": ask_request(can_attach_change)})) }
                }),
            )
            .route(
                "/v1/repos/owner/repo/requests/{reference}",
                get(move |OriginalUri(uri): OriginalUri| {
                    seen.lock().unwrap().push(format!("GET {uri}"));
                    async move {
                        Json(json!({
                            "request": ask_request(can_attach_change),
                            "author": null, "author_record": null, "claimer": null,
                            "asker": {"kind": "user", "user": {"id": "usr_test", "handle": "owner"}},
                            "diff_stat": null,
                            "links": {"resolves": [], "resolved_by": [], "close_named": null},
                            "resolution_rollup": {"total": 0, "merged": 0, "open": 0},
                            "stack_navigation": {"parent": null, "ancestors": [], "ancestors_unavailable": false,
                                "children": {"requests": [], "next_cursor": null}}
                        }))
                    }
                }),
            ),
    )
}

fn ask_request(can_attach_change: bool) -> Value {
    let permissions = json!({"can_view_activity":true,"can_open_discussion":true,"can_reply_to_discussion":true,"can_wait_after_reply":false,"can_comment_on_change":false,"can_edit_identity":true,"can_read_change":false,"can_pull_branch":false,"can_push_branch":false,"can_submit":false,"can_start_work":true,"can_release_work":false,"can_attach_change":can_attach_change,"can_manage_invitees":false,"can_leave_request":false,"can_close":true,"can_reopen":false,"can_merge":false});
    json!({
        "id": "req_ask", "handle": "r-7", "title": "Add dark mode", "description_markdown": "",
        "ask": {"handle": "r-7", "number": 7, "origin": {"kind": "native"},
            "text_markdown": "Follow the system theme.", "asked_at_unix": 1,
            "suggested_branch_name": "add-dark-mode"},
        "change": null, "author_user_id": "usr_test", "author_role": "Owner", "view": "public",
        "state": "Asked", "activity_version": 1, "submitted_at_unix": null, "closed_at_unix": null,
        "closed_by_user_id": null, "close_reason": null, "merged_at_unix": null,
        "merged_by_user_id": null, "merged_head_oid": null, "merged_main_oid": null,
        "created_at_unix": 1, "updated_at_unix": 1, "invitees": [], "permissions": permissions,
        "mergeability": {"status": "NoChangeYet", "current_main_oid": null,
            "request_head_oid": null, "reason": "no change yet"}
    })
}
