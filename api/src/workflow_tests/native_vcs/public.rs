use super::*;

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
    let secret = b"private before anything public\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/key.txt", &secret)],
            vec![upload(&secret)],
        )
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

    let readme = b"public after a native first push\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &readme)],
            vec![upload(&readme)],
        )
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
}
