use crate::support::*;
use axum::{
    Json, Router,
    extract::{OriginalUri, Query},
    http::StatusCode,
    routing::{get, put},
};
use scope_api_contract::{ErrorCode, ErrorResponse, RepositoryActor};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LOADED_VERSION: u64 = 4;

#[test]
fn list_shows_the_queue_grouped_and_searches_on_the_server() {
    let dir = TempDir::new("request-queue-list");
    let server = QueueServer::start(None);

    let value = success(
        server
            .command(dir.path())
            .args(["--json", "--repo", "owner/repo", "request", "list"])
            .args(["--search", "fix", "--limit", "1"])
            .output()
            .unwrap(),
    );
    assert_eq!(value["command"], "request.list");
    let rows = value["result"]["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{value}");
    assert_eq!(rows[0]["section"], "active");
    assert_eq!(rows[0]["attention"]["group"], "needs_you");
    assert_eq!(rows[0]["request"]["handle"], "fix-fresh");
    assert_eq!(rows[1]["attention"]["group"], "unclaimed");
    assert_eq!(
        rows[0]["request"]["stack_parent"]["request"]["handle"],
        "parser-core"
    );
    assert_eq!(rows[1]["request"]["stack_parent"]["kind"], "unavailable");
    assert_eq!(
        server.seen(),
        [
            "GET /v1/repos/owner/repo/requests/queue?section=active&search=fix&limit=1",
            "GET /v1/repos/owner/repo/requests/queue?section=unclaimed&search=fix&limit=1",
        ]
    );

    let output = server
        .command(dir.path())
        .args(["--repo", "owner/repo", "request", "list"])
        .output()
        .unwrap();
    assert_success(&output, "show the request queue");
    let human = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "Needs you",
        "fix-fresh (req_fresh) — fix-fresh · New reply or revision",
        "Waiting on others",
        "fix-claimed (req_claimed) — fix-claimed · Reviewing: @dana",
        "Unclaimed",
        "base parser-core · depth 2",
        "base dependency unavailable · depth 2",
        "More: scope request list --section set-aside | done",
    ] {
        assert!(
            human.contains(expected),
            "missing {expected:?} in:\n{human}"
        );
    }

    assert!(!human.contains("req_hidden"), "{human}");
    assert!(!human.contains("parser-core (req_parent)"), "{human}");

    let value = success(
        server
            .command(dir.path())
            .args(["--json", "--repo", "owner/repo", "request", "list"])
            .args(["--section", "set-aside"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        value["result"]["requests"][0]["attention"]["group"],
        "set_aside"
    );
    assert!(server.seen().contains(
        &"GET /v1/repos/owner/repo/requests/queue?section=set_aside&limit=30".to_string()
    ));

    scope_failure(
        dir.path(),
        ["request", "list", "--state", "open"],
        "unexpected argument '--state'",
    );
}

#[test]
fn snooze_sends_the_loaded_activity_version_and_a_future_time() {
    let dir = TempDir::new("request-queue-snooze");
    let server = QueueServer::start(None);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let value = success(
        server
            .command(dir.path())
            .args(["--json", "--repo", "owner/repo", "request", "snooze"])
            .args(["--request", "req_one", "--for", "tomorrow"])
            .output()
            .unwrap(),
    );

    assert_eq!(value["command"], "request.snooze");
    assert_eq!(value["result"]["request_id"], "req_one");
    let sent = server.attention_body();
    assert_eq!(sent["action"], "snooze");
    assert_eq!(sent["expected_activity_version"], LOADED_VERSION);
    let until = sent["until_unix"].as_u64().unwrap();
    assert!(until > now && until <= now + 2 * 24 * 60 * 60, "{sent}");
}

#[test]
fn a_stale_attention_change_shows_the_activity_that_moved_it() {
    let dir = TempDir::new("request-queue-stale");
    let server = QueueServer::start(Some(Moved::Revision));

    let output = server
        .command(dir.path())
        .args([
            "--repo",
            "owner/repo",
            "request",
            "claim",
            "--request",
            "req_one",
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    for expected in [
        "request has newer activity; refresh before changing attention",
        "fix-one has newer activity since it was loaded.",
        "Revision pushed",
        "Run the command again to act on the current state.",
    ] {
        assert!(
            stderr.contains(expected),
            "missing {expected:?} in:\n{stderr}"
        );
    }
    assert_eq!(server.attention_body()["action"], "claim");
    assert_eq!(
        server.attention_body()["expected_activity_version"],
        LOADED_VERSION
    );
}

#[test]
fn a_request_closed_after_loading_reports_the_refusal_without_retry_advice() {
    let dir = TempDir::new("request-queue-closed");
    let server = QueueServer::start(Some(Moved::Closed));

    let output = server
        .command(dir.path())
        .args([
            "--repo",
            "owner/repo",
            "request",
            "settle",
            "--request",
            "req_one",
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("attention actions require an open request"),
        "{stderr}"
    );
    assert!(!stderr.contains("Run the command again"), "{stderr}");
}

fn success(output: std::process::Output) -> Value {
    assert_success(&output, "run request queue command");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[derive(Clone, Copy)]
enum Moved {
    Revision,
    Closed,
}

impl Moved {
    fn state(self) -> &'static str {
        match self {
            Self::Revision => "Open",
            Self::Closed => "Closed",
        }
    }

    fn refusal(self) -> &'static str {
        match self {
            Self::Revision => "request has newer activity; refresh before changing attention",
            Self::Closed => "attention actions require an open request",
        }
    }
}

struct QueueServer {
    server: TestServer,
    seen: Arc<Mutex<Vec<String>>>,
    attention: Arc<Mutex<Value>>,
}

impl QueueServer {
    fn start(moved: Option<Moved>) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let attention = Arc::new(Mutex::new(Value::Null));
        let detail_loads = Arc::new(AtomicUsize::new(0));
        let queue_seen = seen.clone();
        let attention_sent = attention.clone();
        let repo = repository_response(json!({
            "access": {"actor": serde_json::to_value(RepositoryActor::Member).unwrap()}
        }));
        let app = Router::new()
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
                "/v1/repos/owner/repo/requests/queue",
                get(
                    move |OriginalUri(uri): OriginalUri,
                          Query(query): Query<HashMap<String, String>>| {
                        let seen = queue_seen.clone();
                        async move {
                            seen.lock().unwrap().push(format!("GET {uri}"));
                            Json(queue_page(
                                &query["section"],
                                query["limit"].parse().unwrap(),
                                query.contains_key("cursor"),
                            ))
                        }
                    },
                ),
            )
            .route(
                "/v1/repos/owner/repo/requests/req_one",
                get(move || {
                    let loads = detail_loads.fetch_add(1, Ordering::SeqCst);
                    let detail = match moved {
                        Some(moved) if loads > 0 => {
                            request_detail(LOADED_VERSION + 1, moved.state())
                        }
                        _ => request_detail(LOADED_VERSION, "Open"),
                    };
                    async move { Json(json!({"request": detail,"links":{"resolves":[],"resolved_by":[],"close_named":null},"resolution_rollup":{"total":0,"merged":0,"open":0},"stack_navigation":json!({"parent":null,"ancestors":[],"ancestors_unavailable":false,"children":{"requests":[],"next_cursor":null}})})) }
                }),
            )
            .route(
                "/v1/repos/owner/repo/requests/req_one/attention",
                put(move |Json(body): Json<Value>| {
                    *attention_sent.lock().unwrap() = body;
                    async move {
                        match moved {
                            Some(moved) => {
                                let refusal =
                                    ErrorResponse::new(ErrorCode::Conflict, moved.refusal());
                                (
                                    StatusCode::CONFLICT,
                                    Json(serde_json::to_value(refusal).unwrap()),
                                )
                            }
                            None => (StatusCode::OK, Json(attention_mutation())),
                        }
                    }
                }),
            )
            .route(
                "/v1/repos/owner/repo/requests/req_one/activity",
                get(|| async {
                    Json(json!({
                        "events": [{
                            "id": "event_5", "position": LOADED_VERSION + 1,
                            "actor": {"id": "usr_sam", "handle": "sam"},
                            "kind": "RevisionPushed",
                            "payload": {"RevisionPushed": {
                                "old_head_oid": OID,
                                "new_head_oid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                                "note": null
                            }},
                            "created_at_unix": 50
                        }],
                        "through_position": LOADED_VERSION + 1
                    }))
                }),
            );
        Self {
            server: TestServer::new(app),
            seen,
            attention,
        }
    }

    fn command(&self, cwd: &std::path::Path) -> std::process::Command {
        self.server.command(cwd)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn attention_body(&self) -> Value {
        self.attention.lock().unwrap().clone()
    }
}

fn queue_page(section: &str, limit: usize, next_page: bool) -> Value {
    if next_page {
        return json!({"requests": [], "next_cursor": null, "next_attention_at_unix": null});
    }
    let items = match section {
        "active" => vec![
            queue_item("req_fresh", "fix-fresh", "needs_you", "new_activity", None),
            queue_item(
                "req_claimed",
                "fix-claimed",
                "waiting",
                "claimed_elsewhere",
                Some("dana"),
            ),
        ],
        "unclaimed" => vec![queue_item(
            "req_open",
            "fix-open",
            "unclaimed",
            "unclaimed",
            None,
        )],
        "set_aside" => vec![queue_item(
            "req_waiting",
            "fix-waiting",
            "set_aside",
            "waiting",
            None,
        )],
        _ => Vec::new(),
    };
    let items: Vec<Value> = items.into_iter().take(limit).map(|mut item| {
        if section == "active" || section == "unclaimed" {
            item["request"]["change"]["base"] = json!({"kind":"request","request_id":if section == "active" { "req_parent" } else { "req_hidden" },"revision_id":"rev_pin","head_oid":OID});
            item["request"]["change"]["stack_depth"] = 2.into();
            item["request"]["stack_parent"] = if section == "active" {
                json!({"kind":"available","request":{
                    "id":"req_parent","handle":"parser-core","title":"Parser core","state":"Open",
                    "stack_status":"main","stack_depth":1,"head_oid":OID,"current_revision_id":"rev_parent"
                }})
            } else {
                json!({"kind":"unavailable"})
            };
        }
        item
    }).collect();
    json!({"requests": items, "next_cursor": "next", "next_attention_at_unix": null})
}

fn queue_item(id: &str, name: &str, group: &str, reason: &str, claimer: Option<&str>) -> Value {
    json!({
        "attention_at_unix": 1,
        "request": {
            "id": id, "handle": name, "title": name,
            "change": {"branch_name": name, "base":{"kind":"main","review_base_oid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"base_version":1,"stack_status":"main","stack_depth":1,"main_ancestor_oid": OID, "head_oid": OID, "pushed_at_unix": 1},
            "stack_parent":null,"author_role": "Public",
            "view": "public", "state": "Open",
            "submitted_at_unix": 1, "updated_at_unix": 2,
            "mergeability": {"status": "Ready", "current_main_oid": OID, "request_head_oid": OID, "reason": null}
        },
        "author": {"id": "usr_author", "handle": "author"},
        "attention": attention(group, reason),
        "claimer": claimer.map(|handle| json!({"id": format!("usr_{handle}"), "handle": handle})),
        "next_step": "review"
    })
}

fn attention(group: &str, reason: &str) -> Value {
    json!({
        "group": group, "stack_group": group, "state": "active", "reason": reason, "activity_version": LOADED_VERSION,
        "through_activity_version": LOADED_VERSION, "snoozed_until_unix": null, "revision": 1,
        "can_claim": true, "can_set_aside": true, "can_restore": false, "can_release": false
    })
}

fn attention_mutation() -> Value {
    let mut attention = attention("set_aside", "snoozed");
    attention["state"] = json!("snoozed");
    attention["snoozed_until_unix"] = json!(4_000_000_000_u64);
    json!({"attention": attention, "claimer": null, "next_step": "wait"})
}

fn request_detail(activity_version: u64, state: &str) -> Value {
    let permissions = json!({"can_view_activity":true,"can_open_discussion":true,"can_reply_to_discussion":true,"can_wait_after_reply":false, "can_comment_on_change":false,"can_edit_identity":false,"can_read_change":true,"can_pull_branch":true,"can_push_branch":false,"can_submit":false,"can_start_work":false,"can_release_work":false,"can_attach_change":false,"can_manage_invitees":false,"can_leave_request":false,"can_close":true, "can_reopen":false,"can_merge":true});
    json!({"id":"req_one","handle":"fix-one","title":"Fix one","description_markdown":"","author_user_id":"usr_author","author_role":"Public","view":"public","change":{"branch_name":"fix-one","base":{"kind":"main","review_base_oid":OID},"base_version":1,"stack_status":"main","stack_depth":1,"main_ancestor_oid":OID,"head_oid":OID,"pushed_at_unix":1},"state":state,"activity_version":activity_version,"submitted_at_unix":1,"closed_at_unix":null,"closed_by_user_id":null,"merged_at_unix":null,"merged_by_user_id":null,"merged_head_oid":null,"merged_main_oid":null,"created_at_unix":1,"updated_at_unix":2,"invitees":[],"permissions":permissions,"mergeability":{"status":"Ready","current_main_oid":OID,"request_head_oid":OID,"reason":null}})
}
