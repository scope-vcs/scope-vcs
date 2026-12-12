use super::{Harness, read};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use scope_api_contract::{SERVICE_UNAVAILABLE_MESSAGE, routes};
use scope_vcs::{DeltaOp, NativeRequestRevisionRequest, decode_upload};
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, Mutex},
};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

#[derive(Default)]
pub(crate) struct RequestLog {
    pub(crate) started: Vec<Value>,
    attached: Vec<(String, Value)>,
    reject_revision: bool,
    pub(crate) revisions: Vec<(String, NativeRequestRevisionRequest)>,
    pub(crate) submitted: Vec<String>,
    checks_calls: usize,
}

pub(crate) type SharedRequests = Arc<Mutex<RequestLog>>;

fn summary(id: &str) -> Value {
    json!({"request": {"id": id, "handle": "native-change", "title": "Native change",
        "description_markdown": "", "author_user_id": "usr_test", "author_role": "Owner",
        "view": "private", "change": {"branch_name": "native-change",
        "base": {"kind": "main", "review_base_oid": OID}, "base_version": 1,
        "stack_status": "main", "stack_depth": 1, "main_ancestor_oid": OID, "head_oid": OID,
        "pushed_at_unix": null}, "state": "Draft", "activity_version": 1,
        "submitted_at_unix": null, "closed_at_unix": null, "closed_by_user_id": null,
        "merged_at_unix": null, "merged_by_user_id": null, "merged_head_oid": null,
        "merged_main_oid": null, "created_at_unix": 1, "updated_at_unix": 1, "invitees": [],
        "permissions": {"can_view_activity": true, "can_open_discussion": true,
        "can_reply_to_discussion": true, "can_wait_after_reply": false,
        "can_comment_on_change": true, "can_edit_identity": true, "can_read_change": true,
        "can_pull_branch": true, "can_push_branch": true, "can_submit": true,
        "can_start_work": false, "can_release_work": false, "can_attach_change": false,
        "can_manage_invitees": false, "can_leave_request": false, "can_close": true,
        "can_reopen": false, "can_merge": true},
        "mergeability": {"status": "Draft", "current_main_oid": OID, "request_head_oid": OID,
        "reason": null}}})
}

async fn start(State(log): State<SharedRequests>, Json(body): Json<Value>) -> Json<Value> {
    log.lock().unwrap().started.push(body);
    Json(summary("req_native"))
}

fn ask(attached: bool) -> Value {
    let mut response = summary("req_ask");
    let request = &mut response["request"];
    request["handle"] = json!("r-42");
    request["ask"] = json!({"handle": "r-42", "number": 42, "origin": {"kind": "native"},
        "text_markdown": "Original ask", "asked_at_unix": 1, "suggested_branch_name": "native-change"});
    if !attached {
        request["change"] = Value::Null;
        request["state"] = json!("Asked");
        request["permissions"]["can_attach_change"] = json!(true);
    }
    response
}

async fn attach(
    State(log): State<SharedRequests>,
    Path((_, _, request_id)): Path<(String, String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    log.lock().unwrap().attached.push((request_id, body));
    Json(ask(true))
}

async fn revise(
    State(log): State<SharedRequests>,
    Path((_, _, _, request_id)): Path<(String, String, String, String)>,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let body: NativeRequestRevisionRequest = decode_upload(&body, usize::MAX, u64::MAX).unwrap();
    let mut log = log.lock().unwrap();
    if log.reject_revision {
        return Err(StatusCode::CONFLICT);
    }
    let changed = body.ops.len();
    log.revisions.push((request_id.clone(), body));
    Ok(Json(
        json!({"request_id": request_id, "revision_id": format!("rev_{}", log.revisions.len()),
        "head_oid": OID, "base_zone_seqs": {}, "changed_files": changed, "additions": 1,
        "deletions": 0}),
    ))
}

async fn detail(
    State(log): State<SharedRequests>,
    Path((_, _, request_id)): Path<(String, String, String)>,
) -> Json<Value> {
    let mut detail = match request_id.as_str() {
        "r-42" | "req_ask" => ask(!log.lock().unwrap().attached.is_empty()),
        "req_public" => {
            let mut public = ask(false);
            public["request"]["id"] = json!("req_public");
            public["request"]["view"] = json!("public");
            public
        }
        _ if log.lock().unwrap().submitted.contains(&request_id) => submitted(&request_id),
        _ => summary(&request_id),
    };
    detail["links"] = json!({"resolves": [], "resolved_by": [], "close_named": null});
    detail["resolution_rollup"] = json!({"total": 0, "merged": 0, "open": 0});
    detail["stack_navigation"] = json!({"parent": null, "ancestors": [],
        "ancestors_unavailable": false, "children": {"requests": [], "next_cursor": null}});
    Json(detail)
}

fn submitted(id: &str) -> Value {
    let mut response = summary(id);
    if id == "req_new_head" {
        response["request"]["change"]["head_oid"] = json!("a".repeat(40));
    }
    response["request"]["state"] = json!("Open");
    response["request"]["submitted_at_unix"] = json!(2);
    response["request"]["permissions"]["can_submit"] = json!(false);
    response
}

fn unavailable() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(
            json!({"code": "service_unavailable", "message": SERVICE_UNAVAILABLE_MESSAGE, "retryable": true}),
        ),
    )
}

async fn submit(
    State(log): State<SharedRequests>,
    Path((_, _, request_id)): Path<(String, String, String)>,
) -> (StatusCode, Json<Value>) {
    if request_id == "req_still_draft" {
        return unavailable();
    }
    log.lock().unwrap().submitted.push(request_id.clone());
    if matches!(request_id.as_str(), "req_lost_response" | "req_new_head") {
        return unavailable();
    }
    (StatusCode::OK, Json(submitted(&request_id)))
}

async fn checks(State(log): State<SharedRequests>) -> (StatusCode, Json<Value>) {
    log.lock().unwrap().checks_calls += 1;
    unavailable()
}

pub(crate) fn router(log: SharedRequests) -> Router {
    Router::new()
        .route(&routes::repo_requests("owner", "repo"), post(start))
        .route(routes::VCS_REQUEST_REVISIONS, post(revise))
        .route(routes::REPO_REQUEST, get(detail))
        .route(routes::REPO_REQUEST_CHANGE, post(attach))
        .route(routes::REPO_REQUEST_CHECKS, get(checks))
        .route(routes::REPO_REQUEST_SUBMIT, post(submit))
        .with_state(log)
}

fn request_command(harness: &Harness, action: &str, id: &str) -> std::process::Command {
    let mut command = harness.server.command(harness.work.path());
    command.args(["--repo", "owner/repo", "request", action, "--request", id]);
    command
}

#[test]
fn submit_preserves_receipt_when_checks_are_unavailable() {
    let harness = Harness::new();
    let output = request_command(&harness, "submit", "req_native")
        .arg("--yes")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let receipt = String::from_utf8(output.stdout).unwrap();
    assert!(
        receipt.contains("Submitted") && receipt.contains("scope request ci"),
        "{receipt}"
    );

    let ci = request_command(&harness, "ci", "req_native")
        .output()
        .unwrap();
    assert_eq!(ci.status.code(), Some(6), "{ci:?}");
}

#[test]
fn submit_recovers_only_confirmed_submissions_after_a_503() {
    let harness = Harness::new();
    let submit = |id| {
        request_command(&harness, "submit", id)
            .args(["--yes", "--json"])
            .output()
            .unwrap()
    };
    for id in ["req_still_draft", "req_new_head"] {
        let failed = submit(id);
        assert_eq!(failed.status.code(), Some(6), "{failed:?}");
        let failure: Value = serde_json::from_slice(&failed.stderr).unwrap();
        assert_eq!(failure["code"], "service_unavailable");
    }
    let output = submit("req_lost_response");
    assert!(output.status.success(), "{output:?}");
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["result"]["response"]["request"]["state"], "Open");
    let log = harness.requests.lock().unwrap();
    assert_eq!(log.submitted, ["req_new_head", "req_lost_response"]);
    assert_eq!(log.checks_calls, 0);
}

fn upserted(revision: &NativeRequestRevisionRequest) -> Vec<String> {
    revision
        .ops
        .iter()
        .filter(|op| matches!(op, DeltaOp::Upsert { .. }))
        .map(|op| op.path().as_str().to_string())
        .collect()
}

#[test]
fn native_request_start_uploads_workspace_edits_and_push_sends_new_revisions() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    fs::write(workspace.join("README.md"), "hello native request\n").unwrap();
    fs::create_dir_all(workspace.join("docs")).unwrap();
    fs::write(workspace.join("docs/new.md"), "new\n").unwrap();
    fs::remove_file(workspace.join("docs/old.md")).unwrap();

    let started = harness.run(
        &workspace,
        &[
            "request",
            "start",
            "native-change",
            "--title",
            "Native change",
            "--resolves",
            "r-42",
        ],
    );
    assert_eq!(started["request_id"], "req_native", "{started}");
    assert_eq!(started["revision"]["changed_files"], 3, "{started}");
    let marker: Value =
        serde_json::from_str(&read(workspace.join(".scope-workspace.json"))).unwrap();
    assert_eq!(marker["request"], "req_native");
    {
        let log = harness.requests.lock().unwrap();
        assert_eq!(log.started[0]["name"], "native-change");
        assert_eq!(log.started[0]["resolves"], json!(["r-42"]));
        assert!(log.attached.is_empty());
        assert_eq!(log.started[0]["view"], "private");
        let (request_id, revision) = &log.revisions[0];
        assert_eq!(request_id, "req_native");
        assert_eq!(revision.message, "Native change");
        assert_eq!(upserted(revision), ["/README.md", "/docs/new.md"]);
        assert_eq!(revision.ops.len(), 3);
        assert_eq!(revision.uploaded_objects.len(), 2);
        assert_eq!(revision.base_zone_seqs, marker_frontier(&marker));
    }

    fs::write(workspace.join("docs/new.md"), "newer\n").unwrap();
    let pushed = harness.run(&workspace, &["request", "push"]);
    assert_eq!(pushed["revision"]["revision_id"], "rev_2", "{pushed}");
    let refused = harness.output(&workspace, &["request", "push", "--base", "main"]);
    assert!(!refused.status.success());
    let message = [&refused.stdout[..], &refused.stderr[..]].concat();
    assert!(String::from_utf8_lossy(&message).contains("native workspace"));

    harness.run(&workspace, &["request", "submit", "--yes"]);
    let log = harness.requests.lock().unwrap();
    assert_eq!(log.revisions.len(), 2);
    assert_eq!(
        upserted(&log.revisions[1].1),
        ["/README.md", "/docs/new.md"]
    );
    assert_eq!(log.submitted, ["req_native"]);
    assert_eq!(log.checks_calls, 0);
}

fn marker_frontier(marker: &Value) -> std::collections::BTreeMap<scope_domain::views::ZoneId, u64> {
    serde_json::from_value(marker["frontier"].clone()).unwrap()
}

#[test]
fn native_request_start_for_binds_an_unedited_workspace_to_the_ask() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    let started = harness.run(
        &workspace,
        &["request", "start", "native-change", "--for", "r-42"],
    );
    assert_eq!(started["request_id"], "req_ask");
    assert!(started["revision"].is_null());

    fs::write(workspace.join("README.md"), "later edit").unwrap();
    let pushed = harness.run(&workspace, &["request", "push"]);
    assert_eq!(pushed["request_id"], "req_ask");
    let log = harness.requests.lock().unwrap();
    assert!(log.started.is_empty());
    assert_eq!(
        log.attached,
        [("req_ask".to_string(), json!({"name": "native-change"}))]
    );
    assert_eq!(log.revisions.len(), 1);
    assert_eq!(log.revisions[0].0, "req_ask");
}

#[test]
fn native_request_rejects_other_views_before_mutation_or_upload() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("internal/secret.ts"), "private edit").unwrap();
    let before = read(private.join(".scope-workspace.json"));
    for args in [
        &["request", "start", "native-change", "--for", "req_public"][..],
        &["request", "start", "native-change", "--view", "public"],
        &["request", "push", "--request", "req_public"],
    ] {
        let output = harness.output(&private, args);
        assert!(!output.status.success(), "{args:?}");
    }
    assert_eq!(read(private.join(".scope-workspace.json")), before);
    let log = harness.requests.lock().unwrap();
    assert!(log.started.is_empty() && log.attached.is_empty() && log.revisions.is_empty());
}

#[test]
fn native_request_start_for_recovers_by_pushing_without_reattaching() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    fs::write(workspace.join("README.md"), "edited").unwrap();
    harness.requests.lock().unwrap().reject_revision = true;
    let output = harness.output(
        &workspace,
        &["request", "start", "native-change", "--for", "req_ask"],
    );
    assert!(!output.status.success());
    let failed: Value = serde_json::from_slice(&output.stderr).unwrap();
    let retry = failed["recovery"]["retry_command"].as_array().unwrap();
    assert_eq!(retry[0], "scope");
    let args: Vec<_> = retry.iter().skip(1).map(|v| v.as_str().unwrap()).collect();
    harness.requests.lock().unwrap().reject_revision = false;
    let pushed = harness.run(&workspace, &args);
    assert_eq!(pushed["revision"]["request_id"], "req_ask");
    let log = harness.requests.lock().unwrap();
    assert_eq!(log.attached.len(), 1);
    assert!(log.started.is_empty());
}

#[test]
fn native_request_start_enforces_local_policy_on_attached_changes() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    fs::write(workspace.join("AGENTS.md"), "protected edit").unwrap();
    let refused = harness.output(
        &workspace,
        &["request", "start", "native-change", "--for", "r-42"],
    );
    assert!(!refused.status.success());
    let log = harness.requests.lock().unwrap();
    assert!(log.revisions.is_empty());
}
