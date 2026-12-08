use super::{Harness, read};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    routing::{get, post},
};
use scope_api_contract::routes;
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
    pub(crate) revisions: Vec<(String, NativeRequestRevisionRequest)>,
    pub(crate) submitted: Vec<String>,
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

async fn revise(
    State(log): State<SharedRequests>,
    Path((_, _, _, request_id)): Path<(String, String, String, String)>,
    body: Bytes,
) -> Json<Value> {
    let body: NativeRequestRevisionRequest = decode_upload(&body, usize::MAX, u64::MAX).unwrap();
    let mut log = log.lock().unwrap();
    let changed = body.ops.len();
    log.revisions.push((request_id.clone(), body));
    Json(
        json!({"request_id": request_id, "revision_id": format!("rev_{}", log.revisions.len()),
        "head_oid": OID, "base_zone_seqs": {}, "changed_files": changed, "additions": 1,
        "deletions": 0}),
    )
}

async fn detail(Path((_, _, request_id)): Path<(String, String, String)>) -> Json<Value> {
    let mut detail = summary(&request_id);
    detail["links"] = json!({"resolves": [], "resolved_by": [], "close_named": null});
    detail["resolution_rollup"] = json!({"total": 0, "merged": 0, "open": 0});
    detail["stack_navigation"] = json!({"parent": null, "ancestors": [],
        "ancestors_unavailable": false, "children": {"requests": [], "next_cursor": null}});
    Json(detail)
}

async fn checks(Path((_, _, request_id)): Path<(String, String, String)>) -> Json<Value> {
    Json(
        json!({"request_id": request_id, "head_oid": OID, "state": "no-checks",
        "message": null, "outcome": "clear", "checks": [], "can_approve": false,
        "github_push": null, "changes_github_workflows": false,
        "private_request_on_public_github": false, "review_bots": [],
        "review_bots_enforced": false, "mergeability": {"status": "Draft",
        "current_main_oid": OID, "request_head_oid": OID, "reason": null}}),
    )
}

async fn submit(
    State(log): State<SharedRequests>,
    Path((_, _, request_id)): Path<(String, String, String)>,
) -> Json<Value> {
    log.lock().unwrap().submitted.push(request_id.clone());
    Json(summary(&request_id))
}

pub(crate) fn router(log: SharedRequests) -> Router {
    Router::new()
        .route(&routes::repo_requests("owner", "repo"), post(start))
        .route(routes::VCS_REQUEST_REVISIONS, post(revise))
        .route(routes::REPO_REQUEST, get(detail))
        .route(routes::REPO_REQUEST_CHECKS, get(checks))
        .route(routes::REPO_REQUEST_SUBMIT, post(submit))
        .with_state(log)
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
}

fn marker_frontier(marker: &Value) -> std::collections::BTreeMap<scope_domain::views::ZoneId, u64> {
    serde_json::from_value(marker["frontier"].clone()).unwrap()
}

#[test]
fn native_workspaces_inside_a_parent_git_checkout_start_native_requests() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(harness.work.path())
        .status()
        .unwrap();
    assert!(init.success());
    fs::write(workspace.join("README.md"), "nested\n").unwrap();
    let started = harness.run(&workspace, &["request", "start", "nested-change"]);
    assert_eq!(started["request_id"], "req_native", "{started}");
    assert_eq!(harness.requests.lock().unwrap().revisions.len(), 1);
}

#[test]
fn native_request_start_enforces_local_policy_for_the_selected_view() {
    let harness = Harness::new();
    let workspace = harness.clone_private();
    fs::write(
        workspace.join("internal/secret.ts"),
        "export const secret = 3;\n",
    )
    .unwrap();
    let refused = harness.output(
        &workspace,
        &["request", "start", "public-change", "--view", "public"],
    );
    assert!(!refused.status.success());
    let message = [&refused.stdout[..], &refused.stderr[..]].concat();
    assert!(
        String::from_utf8_lossy(&message).contains("local policy blocks"),
        "{}",
        String::from_utf8_lossy(&message)
    );
    assert!(harness.requests.lock().unwrap().revisions.is_empty());
}
