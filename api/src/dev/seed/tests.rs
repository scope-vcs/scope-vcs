use super::request_discussions::{CONTRIBUTOR_ID, MAINTAINER_ID};
use super::*;
use scope_domain::requests::RequestState;

fn seed_user() -> DevSeedUser {
    DevSeedUser {
        email: "dev@example.com".to_string(),
        handle: "dev".to_string(),
    }
}

fn native_state() -> AppState {
    AppState::test_state()
}

async fn seeded() -> AppState {
    let state = native_state();
    seed(&state, seed_user()).await.unwrap();
    seed(&state, seed_user()).await.unwrap();
    state
}

#[test]
fn local_dev_actor_lookup_is_limited_to_seeded_identities() {
    let actor = |handle| actor_account(seed_user(), handle).map(|actor| actor.id);
    assert_eq!(actor("dev"), Some(seed_user_account(seed_user()).id));
    assert_eq!(actor("river-contributor").unwrap(), CONTRIBUTOR_ID);
    assert_eq!(actor("maya-maintainer").unwrap(), MAINTAINER_ID);
    assert!(actor("unknown").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seed_stores_every_repository_and_request_in_native_scope_vcs() {
    let state = seeded().await;
    let repositories = state.metadata.repositories();
    let names = ["public-demo", "update-demo"].into_iter();
    let fixtures = dependency_repositories::REPOSITORIES.iter();
    for name in names.chain(fixtures.map(|fixture| fixture.name)) {
        let repo = repositories.repository("dev", name).await.unwrap().unwrap();
        assert_eq!(repo.record.vcs_backend, VcsBackend::Native, "{name}");
        assert_eq!(repo.record.lifecycle_state, RepoLifecycleState::Ready);
    }

    let requests = state.metadata.requests();
    let native = state.metadata.native_vcs();
    let ready = requests.request_by_id("req_demo_ready").await.unwrap();
    let ready = ready.unwrap();
    let latest = native.latest_request_revision(&ready.id).await.unwrap();
    let latest = latest.unwrap();
    assert_eq!(latest.revision_id, "event_req_demo_ready_revision_4");
    assert_eq!(latest.head_oid, ready.change().unwrap().head_oid);
    assert_eq!(ready.state(), RequestState::Open);
    let events = state.metadata.requests().request_events_for_tests().await;
    let last_event_at = events
        .unwrap()
        .into_iter()
        .filter(|event| event.id.starts_with("event_req_demo_ready_"))
        .map(|event| event.created_at_unix)
        .max()
        .unwrap();
    assert!(ready.submitted_at_unix().unwrap() > last_event_at);
    assert!(ready.updated_at_unix >= ready.submitted_at_unix().unwrap());
    let anchor = native.request_revision(&ready.id, "event_req_demo_ready_revision_2");
    assert!(anchor.await.unwrap().is_some());

    let accepted = requests.request_by_id("req_demo_accepted").await.unwrap();
    let accepted = accepted.unwrap();
    let main = native.main_state(&accepted.repo_id).await.unwrap().unwrap();
    assert_eq!(accepted.state(), RequestState::Merged);
    assert_eq!(accepted.merged_main_oid(), Some(main.main_oid.as_str()));
    assert_eq!(
        accepted.merged_head_oid(),
        Some(accepted.change().unwrap().head_oid.as_str())
    );
    for (id, state_name) in [
        ("req_demo_working", RequestState::Draft),
        ("req_demo_held", RequestState::Open),
        ("req_demo_rejected", RequestState::Closed),
        ("req_demo_asked_draft", RequestState::Asked),
    ] {
        let request = requests.request_by_id(id).await.unwrap().unwrap();
        assert_eq!(request.state(), state_name, "{id}");
        let revision = native.latest_request_revision(id).await.unwrap().unwrap();
        assert_eq!(revision.head_oid, request.change().unwrap().head_oid);
    }
}
