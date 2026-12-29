use super::{FakeGitHub, Hit, found, reply};
use axum::{
    Json, Router,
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

async fn graphql(h: Hit, Json(body): Json<Value>) -> Response {
    if h.installation() != Some(super::INSTALLATION_ID) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let query = body["query"].as_str().unwrap();
    let variables = &body["variables"];
    if query.contains("issue(number: ") {
        return h.fake.issues.graphql(query);
    }
    if query.contains("resolveReviewThread") {
        let id = variables["id"].as_str().unwrap();
        h.fake
            .resolution_attempts
            .lock()
            .unwrap()
            .push(id.to_string());
        if let Some(error) = h.fake.resolution_error.lock().unwrap().take() {
            return error;
        }
        return reply(json!({ "data": { "resolveReviewThread": {
            "thread": { "id": id, "isResolved": true }
        } } }));
    }
    if query.contains("reviewThreads")
        && variables["number"] == 1
        && variables["owner"] == "octo"
        && variables["name"] == "checks"
    {
        if let Some(error) = h.fake.pulls.refused() {
            return error;
        }
        return reply(json!({ "data": { "repository": {
            "databaseId": super::GITHUB_REPOSITORY_ID,
            "pullRequest": *h.fake.review_threads.lock().unwrap(),
        } } }));
    }
    StatusCode::NOT_FOUND.into_response()
}
