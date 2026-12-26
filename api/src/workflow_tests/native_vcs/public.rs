use super::{super::repo_event_replay::StatementCounter, *};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

#[tokio::test]
async fn native_vcs_anonymous_readers_see_public_files_after_a_native_only_first_push() {
    let native = native_with(RepoLifecycleState::AwaitingFirstPush).await;
    let open = OpenRequest::head(false);
    let sync = SyncRequest {
        snapshot_id: None,
        checkout: None,
        ref_name: "main".into(),
        frontier: BTreeMap::new(),
        include_objects: true,
    };
    assert_eq!(
        native.post("open", "public", None, &open).await.0,
        StatusCode::UNAUTHORIZED
    );
    let outsider = bearer_header_for("user_outsider", "outsider@example.com");
    let opened_by = async |bearer: &str, view: &str| {
        let opened = native.post("open", view, Some(bearer), &open).await;
        opened.0
    };
    let secret = b"private before anything public\n".to_vec();
    native
        .push_files("private", &owner(), &[("/secret/key.txt", &secret)])
        .await;
    for action in ["open", "sync"] {
        let (status, body) = native.post(action, "public", None, &open).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{action}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    assert_eq!(opened_by(&outsider, "public").await, StatusCode::NOT_FOUND);

    let readme = b"public after a native first push\n".to_vec();
    native
        .push_files("private", &owner(), &[("/README.md", &readme)])
        .await;
    let (status, body) = native.post("open", "public", None, &open).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let opened = serde_json::from_slice::<OpenResponse>(&body).unwrap();
    assert_eq!(manifest_paths(&opened, "public"), ["/README.md"]);
    assert!(!opened.inline_manifests.contains_key(&zone("private")));
    let (status, body) = native.post("sync", "public", None, &sync).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let synced = serde_json::from_slice::<SyncResponse>(&body).unwrap();
    assert_eq!(synced.incarnation_id, opened.incarnation_id);
    assert!(synced.objects.iter().any(|object| object.bytes == readme));
    assert!(synced.objects.iter().all(|object| object.bytes != secret));
    for action in ["open", "sync"] {
        let (status, body) = native.post(action, "private", None, &sync).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{action}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    assert_eq!(opened_by(&outsider, "public").await, StatusCode::OK);
    assert_eq!(opened_by(&outsider, "private").await, StatusCode::NOT_FOUND);

    let statements = Arc::new(AtomicUsize::new(0));
    let counting = tracing_subscriber::registry().with(StatementCounter(statements.clone()));
    let owner_id = test_owner_id();
    let repositories = native.state.metadata.repositories();
    repositories
        .git_read_source(TEST_REPO_OWNER, TEST_REPO_NAME, Some(&owner_id))
        .with_subscriber(counting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(statements.load(Ordering::Relaxed), 1);
}
