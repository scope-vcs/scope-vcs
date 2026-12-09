use super::*;
use axum::{body::Bytes, http::header::CONTENT_LENGTH};
use scope_storage::{EncryptedObjectStore, EncryptionKey, MemoryBackend};
use std::{process::Command, time::Duration};

#[tokio::test]
async fn receive_pack_capacity_exhaustion_returns_backpressure() {
    let state = state_with_budget_config(RuntimeBudgetConfig {
        receive_pack_concurrency: 0,
        git_admission_wait: Duration::ZERO,
        ..Default::default()
    })
    .await;

    let response = router(state)
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/git/private/owner/repo/info/refs?service=git-receive-pack")
                .header(AUTHORIZATION, bearer_header())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = response_json(response).await;
    assert_eq!(
        body["message"],
        "Git receive-pack capacity is exhausted; retry later"
    );
}

#[tokio::test]
async fn receive_pack_probe_is_answered_without_a_push_slot() {
    let state = state_with_budget_config(RuntimeBudgetConfig {
        receive_pack_concurrency: 0,
        git_admission_wait: Duration::ZERO,
        git_command_timeout: Duration::from_millis(200),
        ..Default::default()
    })
    .await;
    let post = |length: usize, body: Body| {
        Request::builder()
            .method("POST")
            .uri("/git/private/owner/repo/git-receive-pack")
            .header(AUTHORIZATION, bearer_header())
            .header(CONTENT_TYPE, "application/x-git-receive-pack-request")
            .header(CONTENT_LENGTH, length)
            .body(body)
            .unwrap()
    };

    let probe = router(state.clone())
        .oneshot(post(4, Body::from("0000")))
        .await
        .unwrap();
    assert_eq!(probe.status(), StatusCode::OK);
    assert!(to_bytes(probe.into_body(), 1024).await.unwrap().is_empty());

    let upload = router(state.clone())
        .oneshot(post(4, Body::from("0001")))
        .await
        .unwrap();
    assert_eq!(upload.status(), StatusCode::TOO_MANY_REQUESTS);

    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    sender.send(Ok(Bytes::from_static(b"00"))).await.unwrap();
    let stalled = tokio::time::timeout(
        Duration::from_secs(5),
        router(state).oneshot(post(
            4,
            Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver)),
        )),
    )
    .await
    .expect("a stalled probe ends at the Git command deadline")
    .unwrap();
    assert_eq!(stalled.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(sender);
}

#[tokio::test]
async fn upload_pack_capacity_exhaustion_happens_before_export() {
    let state = state_with_budget_config(RuntimeBudgetConfig {
        upload_pack_concurrency: 0,
        native_vcs_read_concurrency: 0,
        git_admission_wait: Duration::ZERO,
        ..Default::default()
    })
    .await;

    let response = router(state)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/git/private/owner/repo/git-upload-pack")
                .header(AUTHORIZATION, bearer_header())
                .header(CONTENT_TYPE, "application/x-git-upload-pack-request")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains("Git upload-pack capacity is exhausted; retry later"));
    assert!(!body.contains("Native VCS object read capacity"));
}

#[tokio::test]
async fn protocol_v2_capabilities_are_served_without_an_upload_slot() {
    let state = state_with_budget_config(RuntimeBudgetConfig {
        upload_pack_concurrency: 0,
        git_admission_wait: Duration::ZERO,
        ..Default::default()
    })
    .await;
    let capabilities =
        crate::git::upload::v2_capabilities(state.runtime_budgets.git_command_timeout()).unwrap();
    let advertise = |authorization: Option<String>| {
        let mut request = Request::builder()
            .method("GET")
            .uri("/git/private/owner/repo/info/refs?service=git-upload-pack")
            .header("git-protocol", "version=2");
        if let Some(authorization) = authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        request.body(Body::empty()).unwrap()
    };

    let response = router(state.clone())
        .oneshot(advertise(Some(bearer_header())))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
        capabilities
    );

    let anonymous = router(state).oneshot(advertise(None)).await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn git_command_broken_pipe_preserves_child_failure() {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("printf 'real git failure' >&2; exit 42");
    let input = vec![b'x'; 8 * 1024 * 1024];

    let error = git_command_output_with_timeout(&mut command, Some(input), Duration::from_secs(2))
        .unwrap_err();

    assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error.operator_diagnostic(), "real git failure");
}

async fn state_with_budget_config(config: RuntimeBudgetConfig) -> AppState {
    let mut state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let budgets = Arc::new(RuntimeBudgets::from_config(config));
    state.runtime_budgets = budgets.clone();
    state.object_store = Arc::new(BudgetedObjectStore::new(
        Arc::new(EncryptedObjectStore::new(
            Arc::new(MemoryBackend::default()),
            EncryptionKey::new("test", [7; 32]).unwrap(),
        )),
        budgets,
    ));
    state
}
