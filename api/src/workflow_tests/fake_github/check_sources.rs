use super::{FakeGitHub, Hit, InstallationState, found, message, reply};
use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(in crate::workflow_tests) struct FakeCheckSources {
    pub(in crate::workflow_tests) permissions: Mutex<Value>,
    pub(in crate::workflow_tests) protected_contexts: Mutex<Vec<String>>,
    pub(in crate::workflow_tests) ruleset_contexts: Mutex<Vec<String>>,
    pub(in crate::workflow_tests) workflows: Mutex<Vec<Value>>,
    pub(in crate::workflow_tests) rulesets_need_a_paid_plan: AtomicBool,
}

impl Default for FakeCheckSources {
    fn default() -> Self {
        Self {
            permissions: Mutex::new(json!({
                "actions": "read", "checks": "read", "contents": "write", "issues": "read",
                "metadata": "read", "pull_requests": "write", "workflows": "write",
            })),
            protected_contexts: Mutex::default(),
            ruleset_contexts: Mutex::default(),
            workflows: Mutex::default(),
            rulesets_need_a_paid_plan: AtomicBool::default(),
        }
    }
}

fn page_one_or_unpaged(h: &Hit) -> bool {
    h.query.get("page").is_none_or(|page| page == "1")
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new()
        .route("/repositories/{id}", get(repository))
        .route("/repos/{owner}/{name}/branches/{branch}", get(branch))
        .route(
            "/repos/{owner}/{name}/rules/branches/{branch}",
            get(branch_rules),
        )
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
    let contexts = h
        .fake
        .check_sources
        .protected_contexts
        .lock()
        .unwrap()
        .clone();
    reply(json!({
        "name": branch,
        "commit": { "sha": sha },
        "protected": !contexts.is_empty(),
        "protection": {
            "enabled": !contexts.is_empty(),
            "required_status_checks": { "contexts": contexts },
        },
    }))
}

async fn branch_rules(h: Hit) -> Response {
    let sources = &h.fake.check_sources;
    if sources.rulesets_need_a_paid_plan.load(Ordering::SeqCst) {
        return message(
            StatusCode::FORBIDDEN,
            "Upgrade to GitHub Pro or make this repository public to enable this feature.",
        );
    }
    if !page_one_or_unpaged(&h) {
        return reply(json!([]));
    }
    let contexts = sources.ruleset_contexts.lock().unwrap().clone();
    let contexts = contexts.iter().map(|context| json!({ "context": context }));
    reply(json!([
        { "type": "deletion", "ruleset_id": 1 },
        {
            "type": "required_status_checks",
            "ruleset_id": 2,
            "parameters": { "required_status_checks": contexts.collect::<Vec<_>>() },
        },
    ]))
}

async fn workflows(h: Hit) -> Json<Value> {
    let workflows = if page_one_or_unpaged(&h) {
        h.fake.check_sources.workflows.lock().unwrap().clone()
    } else {
        Vec::new()
    };
    Json(json!({ "total_count": workflows.len(), "workflows": workflows }))
}
