use crate::state::AppState;
use scope_domain::{
    repository::collaboration::{RepositoryMember, RepositoryMemberPermissions},
    requests::{CloseRequestMutation, Request},
    views::ViewId,
};
use scope_postgres::db::{RequestStore, public_request_catalog};

pub(crate) fn seeded(public_user_is_member: bool) -> AppState {
    let state = AppState::test_state();
    let mut catalog = public_request_catalog();
    if public_user_is_member {
        let repo = catalog.repositories.get_mut("owner/repo").unwrap();
        repo.collaboration.members.push(RepositoryMember {
            repo_id: "owner/repo".to_string(),
            user_id: "user_public".to_string(),
            permissions: RepositoryMemberPermissions {
                can_push: true,
                can_change_file_visibility: true,
                view: ViewId::parse("private").unwrap(),
            },
            created_at_unix: 1,
            updated_at_unix: 1,
        });
    }
    state
        .metadata
        .admin()
        .seed_catalog_for_tests(catalog)
        .unwrap();
    state
}

pub(crate) async fn close_submitted_request(store: &RequestStore, closer: &str) -> Request {
    store
        .mutate_request_for_tests("req_1", |request| {
            request.lifecycle.submitted_at_unix = Some(4);
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();
    let CloseRequestMutation::Closed { request, .. } =
        crate::use_cases::request_lifecycle::persist_close(
            store,
            crate::use_cases::request_lifecycle::CloseRequestCommand {
                request_id: "req_1".into(),
                actor_user_id: closer.into(),
                reason: None,
                named_request_id: None,
                event_id: "event_closed".into(),
                now_unix: 6,
            },
        )
        .await
        .unwrap()
        .0
    else {
        panic!("submitted request was deleted")
    };
    request
}
