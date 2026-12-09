use super::*;
use scope_api_contract::{CreateRepoResponse, RepoSummaryResponse, VcsBackend as WireVcsBackend};

#[tokio::test]
async fn new_repositories_are_native_and_the_legacy_git_backend_is_refused() {
    let native = native().await;
    for (name, backend) in [("native-repo", Some("native")), ("default-repo", None)] {
        let mut body = serde_json::json!({"name": name});
        if let Some(backend) = backend {
            body["vcs_backend"] = backend.into();
        }
        let (status, bytes) = native
            .call(
                "POST",
                routes::REPOS,
                Some(&owner()),
                Some(body.to_string()),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let created: CreateRepoResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(created.repo.vcs_backend, WireVcsBackend::Native);
        let uri = routes::repo(TEST_REPO_OWNER, name);
        let (status, bytes) = native.call("GET", &uri, Some(&owner()), None).await;
        assert_eq!(status, StatusCode::OK);
        let stored: RepoSummaryResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(stored.vcs_backend, WireVcsBackend::Native);
    }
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
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(String::from_utf8_lossy(&bytes).contains("legacy Git backend is retired"));
    let uri = routes::repo(TEST_REPO_OWNER, "git-repo");
    let (status, _) = native.call("GET", &uri, Some(&owner()), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn retired_legacy_git_endpoints_answer_with_an_upgrade_hint() {
    let native = native().await;
    let outsider = bearer_header_for("user_outsider", "outsider@example.com");
    for uri in [
        routes::repo_push_intents(TEST_REPO_OWNER, TEST_REPO_NAME),
        routes::repo_request_revision_context(TEST_REPO_OWNER, TEST_REPO_NAME, "req_any"),
    ] {
        let (status, _) = native
            .call("POST", &uri, None, Some("{}".to_string()))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        let (status, _) = native
            .call("POST", &uri, Some(&outsider), Some("{}".to_string()))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        let (status, bytes) = native
            .call("POST", &uri, Some(&owner()), Some("{}".to_string()))
            .await;
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {text}");
        assert!(text.contains("update the Scope CLI"), "{uri}: {text}");
    }
    let preview = format!(
        "{}/projection-preview?view=public",
        routes::repo(TEST_REPO_OWNER, TEST_REPO_NAME)
    );
    let (status, _) = native.call("GET", &preview, Some(&owner()), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn git_transport_serves_native_repositories() {
    let native = native().await;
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
    assert_eq!(receive.status(), StatusCode::OK);
    let upload_body = to_bytes(upload.into_body(), 1024 * 1024).await.unwrap();
    let upload_text = String::from_utf8_lossy(&upload_body);
    assert!(
        upload_text.contains("# service=git-upload-pack") && !upload_text.contains("ERR "),
        "{upload_text}"
    );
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
