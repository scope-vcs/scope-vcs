use super::{FakeGitHub, Hit, message, rate_limited, reply};
use axum::{Router, http::StatusCode, response::Response, routing::get};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Default)]
pub(in crate::workflow_tests) struct FakeIssues {
    pub(in crate::workflow_tests) open: Mutex<Vec<Value>>,
    comments: Mutex<HashMap<u64, Vec<Value>>>,
    pub(in crate::workflow_tests) list_reads: AtomicUsize,
    pub(in crate::workflow_tests) comment_reads: AtomicUsize,
    pub(in crate::workflow_tests) list_rate_limited_until: Mutex<Option<u64>>,
    pub(in crate::workflow_tests) comments_unavailable_for: Mutex<Option<u64>>,
    pub(in crate::workflow_tests) repository_gone: AtomicBool,
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new().route("/repos/{owner}/{name}/issues", get(list_issues))
}

async fn list_issues(h: Hit) -> Response {
    let query = |name: &str| h.query[name].as_str();
    assert_eq!(
        (query("state"), query("sort"), query("direction")),
        ("open", "created", "asc")
    );
    h.fake.issues.list_reads.fetch_add(1, Ordering::SeqCst);
    if h.fake.issues.repository_gone.load(Ordering::SeqCst) {
        return message(StatusCode::NOT_FOUND, "Not Found");
    }
    if let Some(reset) = *h.fake.issues.list_rate_limited_until.lock().unwrap() {
        return rate_limited(reset, "API rate limit exceeded for installation ID 7.");
    }
    let comments = h.fake.issues.comments.lock().unwrap();
    let listed = h.page(h.fake.issues.open.lock().unwrap().iter().cloned());
    let listed = listed.into_iter().map(|mut issue| {
        let number = issue["number"].as_u64().unwrap();
        issue["comments"] = comments.get(&number).map_or(0, Vec::len).into();
        issue
    });
    reply(listed.collect::<Vec<_>>())
}

pub(super) fn comments_answer(h: &Hit, number: u64) -> Option<Response> {
    let issues = &h.fake.issues;
    let reported = |issue: &Value| issue["number"] == number && issue.get("pull_request").is_none();
    if !issues.open.lock().unwrap().iter().any(reported) {
        return None;
    }
    issues.comment_reads.fetch_add(1, Ordering::SeqCst);
    if issues.repository_gone.load(Ordering::SeqCst) {
        return Some(message(StatusCode::NOT_FOUND, "Not Found"));
    }
    if *issues.comments_unavailable_for.lock().unwrap() == Some(number) {
        return Some(message(StatusCode::BAD_GATEWAY, "Server Error"));
    }
    let comments = issues.comments.lock().unwrap();
    let comments = comments.get(&number).map_or(&[][..], Vec::as_slice);
    Some(reply(h.page(comments.iter().cloned())))
}
