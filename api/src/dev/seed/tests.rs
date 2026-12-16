use super::*;
use scope_domain::requests::RequestState;

fn seed_user() -> DevSeedUser {
    DevSeedUser {
        email: "dev@example.com".to_string(),
        handle: "dev".to_string(),
    }
}

async fn seeded() -> AppState {
    let state = AppState::test_state();
    seed(&state, seed_user(), false).await.unwrap();
    seed(&state, seed_user(), false).await.unwrap();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupted_showcase_still_opens_without_replacing_existing_data() {
    let state = AppState::test_state();
    let owner = seed_user_account(seed_user());
    let relay = repo(&owner, "relay").unwrap();
    let mut catalog = CatalogFixture::default();
    catalog.users.insert(owner.id.clone(), owner);
    catalog.repositories.insert(relay.record.id.clone(), relay);
    state
        .metadata
        .admin()
        .insert_catalog_for_seed(catalog)
        .await
        .unwrap();
    seed(&state, seed_user(), true).await.unwrap();
    assert!(seed(&state, seed_user(), false).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn showcase_keeps_edits_and_pins_the_complete_parent_tree_on_restart() {
    use crate::{
        auth::Viewer,
        http::{request_presentations::*, requests::get_request},
    };
    use axum::{
        Json,
        extract::{Path, State},
    };
    use scope_api_contract::{PublishRequestPresentation, RequestMergeabilityStatus};

    let state = AppState::test_state();
    let metadata = &state.metadata;
    let other = UserAccount {
        id: "other_user".into(),
        handle: "other".into(),
        email: "other@example.com".into(),
        email_verified: true,
    };
    metadata
        .auth()
        .insert_user_for_tests(other.clone())
        .await
        .unwrap();
    assert!(seed(&state, seed_user(), false).await.is_err());
    assert_eq!(metadata.admin().dev_seed_profile().await.unwrap(), None);
    seed(&state, seed_user(), true).await.unwrap();
    let relay = |id: &str| Path(("dev".into(), "relay".into(), id.into()));
    let detail = |id: &str, viewer| get_request(State(state.clone()), relay(id), viewer);
    let review = "req_relay_order_retries";
    let owner = Viewer::signed_in(seed_user_account(seed_user()));
    let Json(owned) = detail(review, owner).await.unwrap();
    assert!(owned.request.permissions.can_merge);
    assert_eq!(
        owned.request.mergeability.status,
        RequestMergeabilityStatus::Ready
    );
    let Json(guest) = detail(review, Viewer::default()).await.unwrap();
    assert!(!guest.request.permissions.can_merge);
    let public = get_request_presentation(State(state.clone()), Viewer::default(), relay(review));
    assert!(public.await.unwrap().presentation.is_some());
    let idea = detail("req_relay_retention", Viewer::default())
        .await
        .unwrap();
    assert!(idea.request.ask.is_some());
    let private = detail("req_demo_asked_native_private", Viewer::default());
    assert!(private.await.is_err());
    let path = || relay("req_demo_ready");
    let read = || get_request_presentation(State(state.clone()), Viewer::default(), path());
    let Json(published) = read().await.unwrap();
    assert!(published.presentation.is_some());
    let Json(_) = put_request_presentation(
        State(state.clone()),
        Viewer::signed_in(seed_user_account(seed_user())),
        path(),
        Json(PublishRequestPresentation {
            expected_version: published.version,
            expected_revision_id: published.revision_id,
            presentation: None,
        }),
    )
    .await
    .unwrap();
    metadata
        .requests()
        .mutate_request_for_tests("req_demo_ready", |request| {
            request.title = "Owner's local edit".to_string();
        })
        .await
        .unwrap();
    seed(&state, seed_user(), true).await.unwrap();
    assert!(read().await.unwrap().presentation.is_none());
    assert!(seed(&state, seed_user(), false).await.is_err());
    assert_eq!(
        metadata.auth().user_for_tests(&other.id).await.unwrap(),
        Some(other)
    );
    assert_eq!(
        metadata
            .repositories()
            .repository_count_for_tests()
            .await
            .unwrap(),
        1
    );
    let requests = metadata.requests();
    let root = requests
        .request_by_id("req_demo_ready")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(root.title, "Owner's local edit");
    let native = metadata.native_vcs();
    let mut parent = native
        .latest_request_revision(&root.id)
        .await
        .unwrap()
        .unwrap();
    for id in [
        "req_relay_delivery",
        "req_relay_attempts",
        "req_relay_trace",
    ] {
        let child = requests.request_by_id(id).await.unwrap().unwrap();
        let head = native.latest_request_revision(id).await.unwrap().unwrap();
        assert_eq!(
            child.change().unwrap().base,
            scope_domain::requests::RequestBase::Request {
                request_id: parent.request_id.clone(),
                revision_id: parent.revision_id.clone(),
                head_oid: parent.head_oid.clone(),
            }
        );
        assert_eq!(head.base_ops, parent.tree_ops());
        parent = head;
    }

    let repos = metadata.repositories();
    let relay = repos.repository("dev", "relay").await.unwrap().unwrap();
    repos
        .delete_repo(
            "dev",
            "relay",
            &relay.incarnation(),
            &relay.record.owner_user_id,
            crate::persistence::unix_now().unwrap(),
        )
        .await
        .unwrap();
    seed(&state, seed_user(), true).await.unwrap();
    assert!(repos.repository("dev", "relay").await.unwrap().is_none());
    assert!(seed(&state, seed_user(), false).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn existing_showcase_publishes_readable_sources_once_and_keeps_removals() {
    use crate::{persistence::unix_now, use_cases::request_lifecycle::persist_identity_edit};
    use scope_domain::requests::attachments::{
        RequestAttachmentProcessingLane, RequestAttachmentTarget, request_attachment_references,
    };
    use sha2::{Digest, Sha256};

    let state = AppState::test_state();
    let owner = seed_user_account(seed_user());
    relay::seed(&state, seed_catalog(&owner), &owner)
        .await
        .unwrap();
    let requests = state.metadata.requests();
    let media = state.metadata.media();
    let id = "req_relay_delivery";
    let bytes = include_bytes!("relay-media/retry-delivery.png");
    let filename = "retry-delivery.png";
    let prepare =
        |operation_id: String, now_unix| scope_postgres::db::PrepareRequestAttachmentCommand {
            attachment_id: format!("attachment_{operation_id}"),
            upload_id: format!("upload_{operation_id}"),
            operation_id,
            request_id: id.into(),
            actor_user_id: CONTRIBUTOR_ID.into(),
            target: RequestAttachmentTarget::Description,
            filename: filename.into(),
            declared_media_type: "image/png".into(),
            size_bytes: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
            now_unix,
        };
    let now = unix_now().unwrap();
    for suffix in ["", "_1", "_3"] {
        let operation = format!("seed_relay_{filename}{suffix}");
        media
            .prepare_request_attachment(prepare(operation, now - 172_800))
            .await
            .unwrap();
    }
    media.enqueue_expired_attachment_cleanup(now).await.unwrap();
    let resumed = media
        .prepare_request_attachment(prepare(format!("seed_relay_{filename}_2"), now))
        .await
        .unwrap();
    let original = requests
        .request_by_id(id)
        .await
        .unwrap()
        .unwrap()
        .description_markdown;
    seed(&state, seed_user(), true).await.unwrap();
    let published = requests.request_by_id(id).await.unwrap().unwrap();
    let references = request_attachment_references(&published.description_markdown).unwrap();
    let visible = media
        .list_request_attachments_for_viewer(id, None)
        .await
        .unwrap();
    assert_eq!(visible.len(), 3);
    assert_eq!(references.len(), 2);
    assert!(references.contains(&resumed.attachment.id));
    assert!(
        references
            .iter()
            .all(|id| visible.iter().any(|file| &file.id == id))
    );

    seed(&state, seed_user(), true).await.unwrap();
    assert_eq!(
        requests.request_by_id(id).await.unwrap().unwrap(),
        published
    );
    let uploads = media
        .list_request_attachments_for_viewer(id, Some(CONTRIBUTOR_ID))
        .await
        .unwrap();
    assert_eq!(uploads, visible);
    let now = unix_now().unwrap();
    for index in 0..visible.len() {
        let (lease, _) = media
            .claim_processing_job(
                RequestAttachmentProcessingLane::General,
                &format!("relay-test-{index}"),
                now,
                now + 60,
            )
            .await
            .unwrap()
            .unwrap();
        let source = media
            .processing_source_manifest(&lease, now)
            .await
            .unwrap()
            .unwrap();
        state
            .media_storage
            .download_to_writer(&source, &mut tokio::io::sink())
            .await
            .unwrap();
    }

    persist_identity_edit(
        &requests,
        EditRequestIdentityInput {
            request_id: id.into(),
            actor_user_id: CONTRIBUTOR_ID.into(),
            event_id: "remove_relay_evidence".into(),
            title: None,
            description_markdown: Some(original.clone()),
            expected_description_markdown: Some(published.description_markdown),
            now_unix: now,
        },
    )
    .await
    .unwrap();
    seed(&state, seed_user(), true).await.unwrap();
    let edited = requests.request_by_id(id).await.unwrap().unwrap();
    assert_eq!(edited.description_markdown, original);
    assert_eq!(
        media
            .list_request_attachments_for_viewer(id, None)
            .await
            .unwrap()
            .len(),
        1
    );
}
