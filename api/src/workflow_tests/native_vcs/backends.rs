use super::*;
use crate::runtime_budgets::{RuntimeBudgetConfig, RuntimeBudgets};
use scope_api_contract::{CreateRepoResponse, RepoSummaryResponse, VcsBackend as WireVcsBackend};
use std::time::Duration;

#[tokio::test]
async fn native_vcs_repositories_are_created_only_while_native_vcs_is_enabled() {
    for (enabled, status) in [(true, StatusCode::OK), (false, StatusCode::BAD_REQUEST)] {
        let native = native_with(enabled, RepoLifecycleState::Ready).await;
        let body = serde_json::json!({"name": "native-repo", "vcs_backend": "native"});
        let (actual, bytes) = native
            .call(
                "POST",
                routes::REPOS,
                Some(&owner()),
                Some(body.to_string()),
            )
            .await;
        assert_eq!(actual, status, "{}", String::from_utf8_lossy(&bytes));
        if enabled {
            let created: CreateRepoResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(created.repo.vcs_backend, WireVcsBackend::Native);
            let uri = routes::repo(TEST_REPO_OWNER, "native-repo");
            let (status, bytes) = native.call("GET", &uri, Some(&owner()), None).await;
            assert_eq!(status, StatusCode::OK);
            let stored: RepoSummaryResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(stored.vcs_backend, WireVcsBackend::Native);
        }
    }
    for (enabled, expected) in [(true, WireVcsBackend::Native), (false, WireVcsBackend::Git)] {
        let native = native_with(enabled, RepoLifecycleState::Ready).await;
        let (status, bytes) = native
            .call(
                "POST",
                routes::REPOS,
                Some(&owner()),
                Some(serde_json::json!({"name": "default-repo"}).to_string()),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let created: CreateRepoResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(created.repo.vcs_backend, expected);
    }
    let native = native().await;
    let (status, bytes) = native
        .call(
            "POST",
            routes::REPOS,
            Some(&owner()),
            Some(serde_json::json!({"name": "git-repo", "vcs_backend": "git"}).to_string()),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let created: CreateRepoResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(created.repo.vcs_backend, WireVcsBackend::Git);
}

#[tokio::test]
async fn native_vcs_routes_refuse_git_backed_repositories() {
    let native = native().await;
    native.set_backend("git").await;
    let open = OpenRequest::head(false);
    for (action, view, bearer) in [
        ("open", "private", owner()),
        ("sync", "public", member()),
        ("prepare", "private", owner()),
    ] {
        let (status, body) = native.post(action, view, Some(&bearer), &open).await;
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {text}");
        assert!(
            text.contains("stores its history in Git"),
            "{action}: {text}"
        );
    }
}

#[tokio::test]
async fn git_transport_serves_native_repositories_only_while_native_vcs_is_enabled() {
    for enabled in [false, true] {
        let native = native_with(enabled, RepoLifecycleState::Ready).await;
        let advertise = |service: &str| {
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/git/private/owner/repo/info/refs?service={service}"
                ))
                .header(AUTHORIZATION, owner())
                .body(Body::empty())
                .unwrap()
        };
        let receive = native
            .app
            .clone()
            .oneshot(advertise("git-receive-pack"))
            .await
            .unwrap();
        let upload = native
            .app
            .clone()
            .oneshot(advertise("git-upload-pack"))
            .await
            .unwrap();
        let receive_status = receive.status();
        let upload_body = to_bytes(upload.into_body(), 1024 * 1024).await.unwrap();
        let upload_text = String::from_utf8_lossy(&upload_body);
        if enabled {
            assert_eq!(receive_status, StatusCode::OK);
            assert!(
                upload_text.contains("# service=git-upload-pack") && !upload_text.contains("ERR "),
                "{upload_text}"
            );
        } else {
            assert_eq!(receive_status, StatusCode::SERVICE_UNAVAILABLE);
            assert!(
                upload_text.contains("ERR ") && upload_text.contains("not enabled"),
                "{upload_text}"
            );
        }
    }
}

#[tokio::test]
async fn native_vcs_seals_inline_objects_at_rest() {
    let native = native().await;
    let secret = b"inline private bytes never stored in the clear\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/inline.txt", &secret)],
            vec![upload(&secret)],
        )
        .await;
    let stored = native
        .state
        .metadata
        .native_vcs()
        .inline_objects(TEST_REPO_ID, &zone("private"), 16, 1 << 20)
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    let (id, sealed) = &stored[0];
    assert_eq!(*id, blob_id(&secret));
    assert!(!sealed.windows(secret.len()).any(|window| window == secret));
    let fetched = native
        .objects("private", &owner(), vec![blob_id(&secret)])
        .await;
    assert_eq!(fetched, [(blob_id(&secret), secret)]);
}

#[tokio::test]
async fn native_vcs_heavy_operations_wait_for_admission() {
    let native = native().await;
    let mut state = native.state.clone();
    state.runtime_budgets = Arc::new(RuntimeBudgets::from_config(RuntimeBudgetConfig {
        native_vcs_write_concurrency: 1,
        native_vcs_read_concurrency: 1,
        git_admission_wait: Duration::ZERO,
        ..Default::default()
    }));
    let limited = Native {
        app: router(state.clone()),
        state: state.clone(),
    };
    let contents = b"admitted\n".to_vec();
    let ops = [upsert("/docs/admitted.txt", &contents)];
    let ticket = limited.prepare("public", &member(), &ops).await;

    let writing = state
        .runtime_budgets
        .admit_native_vcs_write()
        .await
        .unwrap();
    let (status, body) = limited
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id.clone(),
            &ops,
            vec![upload(&contents)],
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        String::from_utf8_lossy(&body).contains("Native VCS write capacity is exhausted"),
        "{}",
        String::from_utf8_lossy(&body)
    );
    let merge = scope_vcs::MergeRequest {
        base_zone_seqs: BTreeMap::new(),
        request_ops: ops.to_vec(),
        uploaded_objects: vec![upload(&contents)],
        message: "merge".into(),
        expected_incarnation_id: None,
    };
    let (status, _) = limited
        .post("merge", "public", Some(&member()), &merge)
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    drop(writing);
    let (status, body) = limited
        .apply_raw(
            "public",
            &member(),
            ticket.ticket_id,
            &ops,
            vec![upload(&contents)],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    let reading = state.runtime_budgets.admit_native_vcs_read().await.unwrap();
    let objects = scope_vcs::ObjectsRequest {
        object_ids: vec![blob_id(&contents)],
    };
    let (status, _) = limited
        .post("objects", "public", Some(&member()), &objects)
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    drop(reading);
    assert_eq!(
        limited
            .objects("public", &member(), vec![blob_id(&contents)])
            .await,
        [(blob_id(&contents), contents)]
    );
}
