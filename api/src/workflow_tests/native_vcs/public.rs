use super::*;

#[tokio::test]
async fn native_vcs_anonymous_readers_see_public_files_after_a_native_only_first_push() {
    let native = native_with(true, RepoLifecycleState::AwaitingFirstPush).await;
    let open = OpenRequest {
        ref_name: "main".into(),
        include_history: false,
    };
    let sync = SyncRequest {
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

#[tokio::test]
async fn native_vcs_rejects_declared_sizes_that_contradict_published_objects() {
    let native = native().await;
    let readme = b"already published\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/README.md", &readme)],
            vec![upload(&readme)],
        )
        .await;
    let before = native.sync("public", &member(), false).await.frontier;
    let declared = |path: &str, size_bytes: u64| DeltaOp::Upsert {
        path: ScopePath::parse(path).unwrap(),
        mode: FileMode::Regular,
        object_id: blob_id(&readme),
        size_bytes,
    };
    let honest = declared("/copy.md", readme.len() as u64);
    let ticket = native
        .prepare("public", &member(), std::slice::from_ref(&honest))
        .await;
    assert!(ticket.missing_object_ids.is_empty());
    let attempts = [
        (vec![declared("/copy.md", 999)], "999"),
        (
            vec![honest, declared("/other.md", 999)],
            "conflicting sizes",
        ),
    ];
    for (ops, expected) in attempts {
        let request = PrepareRequest {
            expected_zone_seqs: BTreeMap::new(),
            ops: ops.clone(),
            expected_incarnation_id: None,
        };
        let (status, body) = native
            .post("prepare", "public", Some(&member()), &request)
            .await;
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::BAD_REQUEST, "prepare: {text}");
        assert!(text.contains(expected), "prepare: {text}");
        let (status, body) = native
            .apply_raw(
                "public",
                &member(),
                ticket.ticket_id.clone(),
                &ops,
                Vec::new(),
            )
            .await;
        let text = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::BAD_REQUEST, "apply: {text}");
        assert!(text.contains(expected), "apply: {text}");
    }
    assert_eq!(
        native.sync("public", &member(), false).await.frontier,
        before
    );
}

#[tokio::test]
async fn native_vcs_sync_pages_history_and_advances_frontier_only_for_delivered_deltas() {
    use crate::vcs::{SyncLimits, sync_for_tests};

    let native = native().await;
    let a = b"public one\n".to_vec();
    let b = b"public two\n".to_vec();
    let s = b"private one\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/a.txt", &a)],
            vec![upload(&a)],
        )
        .await;
    native
        .push(
            "private",
            &owner(),
            &[upsert("/b.txt", &b), upsert("/secret/s.txt", &s)],
            vec![upload(&b), upload(&s)],
        )
        .await;

    let limits = SyncLimits {
        max_deltas: 1,
        max_ops: 8,
        max_bytes: 1024 * 1024,
        max_inline_bytes: a.len() as u64,
    };
    let page1 = sync_for_tests(
        &native.state,
        &owner(),
        "private",
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        SyncRequest {
            ref_name: "main".into(),
            frontier: BTreeMap::new(),
            include_objects: true,
        },
        limits,
    )
    .await
    .unwrap();
    assert!(page1.has_more);
    assert_eq!(page1.deltas.values().map(Vec::len).sum::<usize>(), 1);
    assert!(
        page1.frontier.get(&zone("private")).copied().unwrap_or(0)
            + page1.frontier.get(&zone("public")).copied().unwrap_or(0)
            == 1
    );

    let mut frontier = page1.frontier;
    let mut total_deltas = page1.deltas.values().map(Vec::len).sum::<usize>();
    let mut pages = 1;
    loop {
        let page = sync_for_tests(
            &native.state,
            &owner(),
            "private",
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            SyncRequest {
                ref_name: "main".into(),
                frontier: frontier.clone(),
                include_objects: true,
            },
            limits,
        )
        .await
        .unwrap();
        pages += 1;
        total_deltas += page.deltas.values().map(Vec::len).sum::<usize>();
        frontier = page.frontier;
        if !page.has_more {
            break;
        }
        assert!(pages <= 5, "sync pagination failed to terminate");
    }
    assert_eq!(pages, 3);
    assert_eq!(total_deltas, 3);
    assert_eq!(
        frontier,
        BTreeMap::from([(zone("private"), 1), (zone("public"), 2)])
    );
}
