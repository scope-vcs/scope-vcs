use super::{ViewId, new_client_mutation_id, start_view};
use crate::api::RepositoryActor;
use scope_domain::views::Views;

#[test]
fn client_mutation_ids_are_unique_across_kinds() {
    let mut ids = std::collections::HashSet::new();
    for kind in ["discussion", "reply", "discussion", "reply"] {
        assert!(ids.insert(new_client_mutation_id(kind).unwrap()));
    }
}

fn agent_views() -> Views {
    serde_json::from_value(serde_json::json!({
        "zones": ["public", "private", "agent"],
        "views": [
            {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
            {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
            {"id": "agent", "name": "Agent", "zones": ["agent", "public"], "readers": "assigned"},
        ],
    }))
    .unwrap()
}

fn access(actor: RepositoryActor, view: &str) -> crate::api::RepositoryAccessResponse {
    crate::api::RepositoryAccessResponse {
        actor,
        view: Some(ViewId::parse(view).unwrap()),
        can_push: false,
        can_change_file_visibility: false,
        can_manage_members: false,
        can_delete_repo: false,
    }
}
#[test]
fn request_view_defaults_follow_repository_access() {
    let views = agent_views();
    for (actor, view) in [
        (RepositoryActor::Owner, "private"),
        (RepositoryActor::Member, "private"),
        (RepositoryActor::Member, "agent"),
        (RepositoryActor::Public, "public"),
    ] {
        assert_eq!(
            start_view(&access(actor, view), &views, None).unwrap(),
            ViewId::parse(view).unwrap()
        );
    }
}

#[test]
fn an_unreachable_import_check_is_reported_without_failing_the_request() {
    let client = crate::api::http_client_builder().build().unwrap();
    let api = crate::api::ApiSession::new(
        &client,
        "http://127.0.0.1:1",
        crate::api::Bearer::Issued("token"),
    );
    let target = crate::api::RequestTarget {
        owner: "owner",
        repo: "repo",
        request_id: "req_1",
    };

    let lines =
        super::render::import_change_lines(&super::check_imports(api, target), &agent_views());

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("  imports: not checked"), "{lines:?}");
}
