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
    assert_eq!(pending_cleanup_count(&state).await, 0);
}

#[tokio::test]
async fn native_repo_deletion_keeps_slab_ledger_rows_until_their_bucket_delete_succeeds() {
    let mut state = test_state_with_repo();
    cache_test_jwks(&state);
    let big = "slab bytes\n".repeat(32 * 1024);
    seed_main(&state, "initial", &[("/assets/big.txt", big.as_str())]).await;
    assert_eq!(state.test_object_backend.object_count(), 1);
    let response = delete_repo(&state).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_repo_deleted(&state).await;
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
