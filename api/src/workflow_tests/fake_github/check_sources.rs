use super::{FakeGitHub, Hit, InstallationState, found, reply};
use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new()
        .route("/repositories/{id}", get(repository))
        .route(
            "/repositories/{id}/git/trees/main",
            get(|h: Hit| async move {
                if repository(h).await.status() != StatusCode::OK {
                    return StatusCode::NOT_FOUND.into_response();
                }
                Json(json!({"truncated": false, "tree": [
                    {"path": "docs", "type": "tree"},
                    {"path": "first.txt", "type": "blob"}
                ]}))
                .into_response()
            }),
        )
        .route("/repos/{owner}/{name}/branches/{branch}", get(branch))
        .route("/repos/{owner}/{name}/actions/workflows", get(workflows))
}

async fn repository(h: Hit) -> Response {
    let installation = h.installation();
    let states = |id| h.fake.installation_states.lock().unwrap().get(&id).copied();
    let suspended = installation.and_then(states) == Some(InstallationState::Suspended);
    if suspended {
        return StatusCode::FORBIDDEN.into_response();
    }
    let repositories = h.fake.installation_repositories.lock().unwrap();
    let mut listed = repositories
        .iter()
        .filter(|(id, _)| Some(*id) == installation);
    let repository = listed.find(|(_, repository)| repository["id"] == h.id("id"));
    found(repository.map(|(_, repository)| repository.clone()))
}

async fn branch(h: Hit) -> Response {
    let branch = &h.path["branch"];
    let Some(sha) = h.fake.branch_head_of(&h.full_name(), branch) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    reply(json!({
        "name": branch,
        "commit": { "sha": sha },
        "protected": false,
        "protection": { "enabled": false, "required_status_checks": { "contexts": [] } },
    }))
}

async fn workflows() -> Json<Value> {
    Json(json!({ "total_count": 0, "workflows": [] }))
}
