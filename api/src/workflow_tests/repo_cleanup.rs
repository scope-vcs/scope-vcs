use super::*;
use axum::body::Bytes;
use scope_storage::{
    BackendError, MemoryBackend, MultipartUpload, ObjectBackend, RemoteReader, UploadedPart,
};

struct DeleteFailsBackend(Arc<MemoryBackend>);

#[async_trait::async_trait]
impl ObjectBackend for DeleteFailsBackend {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        self.0.put(key, bytes).await
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        self.0.begin(key).await
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError> {
        self.0.upload_part(upload, part_number, bytes).await
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        self.0.complete(upload, parts).await
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.0.abort(upload).await
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        self.0.abort_incomplete(key).await
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        self.0.read(key).await
    }

    async fn delete(&self, _key: &str) -> Result<(), BackendError> {
        Err(BackendError::new("delete failed"))
    }
}

fn request_object_shelf(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
) -> PathBuf {
    state.repository_engine.cache_root().join(format!(
        "{}test.git",
        request_object_shelf_prefix(incarnation)
    ))
}

fn cleanup_paths(state: &AppState, suffix: &str) -> (PathBuf, PathBuf, PathBuf) {
    let incarnation = test_repo_incarnation();
    let raw = state.repository_engine.repository_path(&incarnation);
    let request_refs = request_object_shelf(state, &incarnation);
    let rx = git_repo_storage_root(state).join("git-rx").join(format!(
        "{}-{suffix}.git",
        repository_storage_key(&incarnation)
    ));
    for path in [&raw, &request_refs, &rx] {
        fs::create_dir_all(path).unwrap();
    }
    (raw, request_refs, rx)
}

fn assert_cleanup_paths(paths: &(PathBuf, PathBuf, PathBuf), exist: bool) {
    for path in [&paths.0, &paths.1, &paths.2] {
        assert_eq!(
            path.exists(),
            exist,
            "unexpected state for {}",
            path.display()
        );
    }
}

async fn pending_cleanup_count(state: &AppState) -> usize {
    state
        .metadata
        .cleanup()
        .pending_repo_storage_cleanups_for_tests()
        .await
        .unwrap()
        .len()
}

async fn delete_repo(state: &AppState) -> Response {
    api_request(
        router(state.clone()),
        "DELETE",
        "/v1/repos/owner/repo",
        Some(&bearer_header()),
        None,
    )
    .await
}

async fn assert_repo_deleted(state: &AppState) {
    assert!(
        find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn delete_repo_route_requires_owner_and_removes_storage() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let paths = cleanup_paths(&state, "test");
    let non_owner = api_request(
        router(state.clone()),
        "DELETE",
        "/v1/repos/owner/repo",
        Some(&bearer_header_for("user_stranger", "stranger@example.com")),
        None,
    )
    .await;
    assert_eq!(non_owner.status(), StatusCode::NOT_FOUND);

    let response = delete_repo(&state).await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["id"], TEST_REPO_ID);
    assert_eq!(body["deleted"], true);
    assert_repo_deleted(&state).await;
    assert_cleanup_paths(&paths, false);
}

#[tokio::test]
async fn cleanup_removes_only_the_deleted_repository_incarnation() {
    let state = test_state_with_repo();
    let deleted =
        scope_domain::repository::RepositoryIncarnation::new(TEST_REPO_ID, "repoi_deleted_cleanup")
            .unwrap();
    let recreated = scope_domain::repository::RepositoryIncarnation::new(
        TEST_REPO_ID,
        "repoi_recreated_cleanup",
    )
    .unwrap();
    let deleted_raw = state.repository_engine.repository_path(&deleted);
    let recreated_raw = state.repository_engine.repository_path(&recreated);
    let deleted_refs = request_object_shelf(&state, &deleted);
    let recreated_refs = request_object_shelf(&state, &recreated);
    let rx_root = git_repo_storage_root(&state).join("git-rx");
    let deleted_rx = rx_root.join(format!("{}-test.git", repository_storage_key(&deleted)));
    let recreated_rx = rx_root.join(format!("{}-test.git", repository_storage_key(&recreated)));
    for path in [
        &deleted_raw,
        &recreated_raw,
        &deleted_refs,
        &recreated_refs,
        &deleted_rx,
        &recreated_rx,
    ] {
        fs::create_dir_all(path).unwrap();
    }

    crate::git::storage::delete_repo_storage(
        &state,
        &scope_domain::repo_actions::RepoStorageCleanup {
            owner_handle: TEST_REPO_OWNER.to_string(),
            repo_name: TEST_REPO_NAME.to_string(),
            incarnation: deleted,
        },
    )
    .unwrap();

    assert!(!deleted_raw.exists());
    assert!(!deleted_refs.exists());
    assert!(!deleted_rx.exists());
    assert!(recreated_raw.exists());
    assert!(recreated_refs.exists());
    assert!(recreated_rx.exists());
}

#[tokio::test]
async fn delete_repo_route_records_pending_cleanup_when_bucket_delete_fails() {
    let mut state = git_test_state_with_readme().await;
    cache_test_jwks(&state);
    state.object_store = Arc::new(DeleteFailsObjectStore);
    let paths = cleanup_paths(&state, "delete-fails");
    let response = delete_repo(&state).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_repo_deleted(&state).await;
    assert!(
        !state
            .metadata
            .cleanup()
            .pending_source_blob_cleanups_for_tests()
            .await
            .unwrap()
            .is_empty()
    );
    assert_cleanup_paths(&paths, false);
}

#[tokio::test]
async fn delete_repo_route_records_pending_filesystem_cleanup_when_storage_delete_fails() {
    let state = git_test_state_with_readme().await;
    cache_test_jwks(&state);
    let raw_repo = state
        .repository_engine
        .repository_path(&test_repo_incarnation());
    let request_ref_repo = request_object_shelf(&state, &test_repo_incarnation());
    let storage_root = git_repo_storage_root(&state);
    let rx_root = storage_root.join("git-rx");
    fs::create_dir_all(&raw_repo).unwrap();
    fs::create_dir_all(&request_ref_repo).unwrap();
    fs::create_dir_all(&storage_root).unwrap();
    if rx_root.is_dir() {
        fs::remove_dir_all(&rx_root).unwrap();
    } else if rx_root.exists() {
        fs::remove_file(&rx_root).unwrap();
    }
    fs::write(&rx_root, "not a directory").unwrap();

    let response = delete_repo(&state).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_repo_deleted(&state).await;
    assert_eq!(pending_cleanup_count(&state).await, 1);
    assert!(!raw_repo.exists());
    assert!(!request_ref_repo.exists());
    assert!(rx_root.exists());

    fs::remove_file(&rx_root).unwrap();
    drain_pending_repo_storage_deletions(&state).await.unwrap();
    assert_eq!(pending_cleanup_count(&state).await, 0);
}

#[tokio::test]
async fn native_repo_deletion_keeps_slab_ledger_rows_until_their_bucket_delete_succeeds() {
    let mut state = test_state_with_repo();
    cache_test_jwks(&state);
    let big = "slab bytes\n".repeat(32 * 1024);
    seed_main(&state, "initial", &[("/assets/big.txt", big.as_str())]).await;
    assert_eq!(state.test_object_backend.object_count(), 1);
    let paths = cleanup_paths(&state, "native-delete-fails");
    let response = delete_repo(&state).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_repo_deleted(&state).await;
    assert_cleanup_paths(&paths, false);
    let store = state.metadata.native_vcs();
    let ledger = store.list_all_orphan_slabs(i64::MAX, 10).await.unwrap();
    assert_eq!(ledger.len(), 1);
    let slab_key = ledger[0].object_key.clone();

    let healthy_backend = state.object_backend.clone();
    state.object_backend = Arc::new(DeleteFailsBackend(state.test_object_backend.clone()));
    assert!(
        crate::vcs::compaction::reclaim_all_orphan_slabs(&state, i64::MAX)
            .await
            .is_err()
    );
    let retained = store.list_all_orphan_slabs(i64::MAX, 10).await.unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].object_key, slab_key);
    assert!(state.test_object_backend.object(&slab_key).is_some());

    state.object_backend = healthy_backend;
    assert_eq!(
        crate::vcs::compaction::reclaim_all_orphan_slabs(&state, i64::MAX)
            .await
            .unwrap(),
        1
    );
    assert_eq!(state.test_object_backend.object_count(), 0);
    assert!(
        store
            .list_all_orphan_slabs(i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
}
