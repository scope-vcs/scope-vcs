use scope_api_contract::{
    RepoLifecycleState, RepoSummaryResponse, RepositoryAccessResponse, RepositoryActor, VcsBackend,
};
use serde_json::Value;

pub(crate) fn repository_response(overrides: Value) -> Value {
    let mut repo = serde_json::to_value(RepoSummaryResponse {
        description: None,
        website_url: None,
        id: "repo_one".into(),
        owner_handle: "owner".into(),
        name: "repo".into(),
        git_remote_url: "https://scope.example/git/public/owner/repo".into(),
        lifecycle_state: RepoLifecycleState::Ready,
        vcs_backend: VcsBackend::Native,
        change_version: 1,
        content_version: 1,
        access: RepositoryAccessResponse {
            actor: RepositoryActor::Public,
            view: Some(scope_api_contract::ViewId::parse("public").unwrap()),
            can_push: false,
            can_change_file_visibility: false,
            can_manage_members: false,
            can_delete_repo: false,
        },
        zones: scope_api_contract::Views::from(&scope_domain::views::Views::builtin()).zones,
        views: scope_api_contract::Views::from(&scope_domain::views::Views::builtin()).views,
        open_request_count: 0,
        max_push_bytes: None,
    })
    .unwrap();
    merge(&mut repo, overrides);
    repo
}

pub(crate) fn request_detail(mut request: Value) -> Value {
    let links = request
        .as_object_mut()
        .unwrap()
        .remove("links")
        .unwrap_or_else(
            || serde_json::json!({"resolves": [], "resolved_by": [], "close_named": null}),
        );
    serde_json::json!({
        "author": {"id": request["author_user_id"], "handle": "owner"},
        "request": request,
        "links": links,
        "resolution_rollup": {"total": 0, "merged": 0, "open": 0},
        "stack_navigation": {"parent": null, "ancestors": [], "ancestors_unavailable": false,
            "children": {"requests": [], "next_cursor": null}},
    })
}

fn merge(value: &mut Value, overrides: Value) {
    if let (Some(value), Some(overrides)) = (value.as_object_mut(), overrides.as_object()) {
        for (key, replacement) in overrides {
            merge(
                value.entry(key.clone()).or_insert(Value::Null),
                replacement.clone(),
            );
        }
    } else {
        *value = overrides;
    }
}
