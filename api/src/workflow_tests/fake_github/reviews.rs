use super::{FakeGitHub, Hit, found, reply};
use axum::{
    Json, Router,
    extract::State as AxumState,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};

impl FakeGitHub {
    pub(crate) fn report_permission(&self, login: &str, permission: Option<(&'static str, u64)>) {
        let mut permissions = self.collaborator_permissions.lock().unwrap();
        permissions.insert(login.to_string(), permission);
    }

    pub(crate) fn report_pull_review(&self, review: Value, comments: Vec<Value>) {
        let mut reported = self.review_comments.lock().unwrap();
        for mut comment in comments {
            comment["pull_request_review_id"] = review["id"].clone();
            reported.insert(comment["id"].as_u64().unwrap(), comment);
        }
        let mut reviews = self.pull_reviews.lock().unwrap();
        reviews.insert(review["id"].as_u64().unwrap(), review);
    }
}

fn review_listing(comment: &Value) -> Value {
    let mut listed = comment.clone();
    for field in [
        "subject_type",
        "side",
        "line",
        "start_line",
        "original_line",
        "original_start_line",
    ] {
        listed[field] = Value::Null;
    }
    listed
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new()
        .route("/graphql", post(graphql))
        .route(
            "/repos/{owner}/{repo}/pulls/{number}/reviews/{id}",
            get(review),
        )
        .route(
            "/repos/{owner}/{repo}/pulls/{number}/reviews/{id}/comments",
            get(review_comments),
        )
        .route(
            "/repos/{owner}/{repo}/collaborators/{username}/permission",
            get(permission),
        )
        .route(
            "/repos/{owner}/{repo}/pulls/comments/{id}",
            get(review_comment),
        )
}

async fn graphql(
    AxumState(fake): AxumState<Arc<FakeGitHub>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let threads = fake.review_threads.lock().unwrap();
    if body["variables"]["number"].is_u64() {
        let mut nodes = threads.values().cloned().collect::<Vec<_>>();
        nodes.sort_by_key(|thread| thread["id"].as_str().map(str::to_string));
        return Json(json!({ "data": { "repository": {
            "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": nodes,
            } },
        } } }));
    }
    let node_id = body["variables"]["id"].as_str().unwrap_or_default();
    Json(json!({ "data": { "node": threads.get(node_id).cloned() } }))
}

async fn review(h: Hit) -> Response {
    let reviews = h.fake.pull_reviews.lock().unwrap();
    found(reviews.get(&h.id("id")).cloned())
}

async fn review_comments(h: Hit) -> Json<Vec<Value>> {
    let comments = h.fake.review_comments.lock().unwrap();
    let comments = comments.values();
    let comments = comments.filter(|comment| comment["pull_request_review_id"] == h.id("id"));
    let mut comments = comments.map(review_listing).collect::<Vec<_>>();
    comments.sort_by_key(|comment| comment["id"].as_u64());
    Json(comments)
}

async fn permission(h: Hit) -> Response {
    h.fake.permission_reads.fetch_add(1, Ordering::SeqCst);
    let username = &h.path["username"];
    let permissions = h.fake.collaborator_permissions.lock().unwrap();
    match permissions.get(username) {
        Some(Some((permission, account_id))) => reply(json!({
            "permission": permission,
            "role_name": permission,
            "user": { "login": username, "id": account_id },
        })),
        Some(None) => StatusCode::FORBIDDEN.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn review_comment(h: Hit) -> Response {
    let comments = h.fake.review_comments.lock().unwrap();
    found(comments.get(&h.id("id")).cloned())
}
