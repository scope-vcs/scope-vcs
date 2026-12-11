use super::*;

#[tokio::test]
async fn native_checkout_identity_survives_a_commit_during_open_and_final_sync() {
    let native = native().await;
    native.seed_main().await;
    let baseline = native.open("private", &owner()).await;
    let push_after_capture = |path: &'static str| {
        let writer = Native {
            app: native.app.clone(),
            state: native.state.clone(),
        };
        let push: futures_util::future::BoxFuture<'static, ()> = Box::pin(async move {
            writer
                .push(
                    "private",
                    &owner(),
                    &[upsert(path, path.as_bytes())],
                    vec![upload(path.as_bytes())],
                )
                .await;
        });
        std::cell::Cell::new(Some(push))
    };
    let opened = crate::vcs::AFTER_CHECKOUT_SNAPSHOT
        .scope(
            push_after_capture("/second"),
            native.open("private", &owner()),
        )
        .await;
    assert_eq!(opened.change_id, baseline.change_id);
    assert_eq!(opened.inline_manifests, baseline.inline_manifests);
    let second = native.open("private", &owner()).await;
    assert_ne!(second.change_id, baseline.change_id);
    let synced = crate::vcs::AFTER_CHECKOUT_SNAPSHOT
        .scope(
            push_after_capture("/third"),
            native.sync("private", &owner(), true),
        )
        .await;
    assert!(!synced.has_more);
    assert_eq!(synced.change_id, second.change_id);
    assert_eq!(synced.frontier[&zone("public")], 2);
    assert_eq!(synced.deltas[&zone("public")].len(), 2);
    assert!(
        !synced
            .objects
            .iter()
            .any(|object| object.bytes == b"/third")
    );
    assert_ne!(
        native.open("private", &owner()).await.change_id,
        synced.change_id
    );
}

#[tokio::test]
async fn native_checkout_pages_reject_changed_heads_and_policy_and_offer_safe_refresh() {
    let native = native().await;
    native.seed_main().await;
    let first = native.open("private", &owner()).await;
    let initial = native.sync("private", &owner(), false).await;
    assert_eq!(initial.change_id, first.change_id);
    let mut request = OpenRequest::head(false);
    request.max_manifest_entries = Some(1);
    let first_page: OpenResponse = native.ok("open", "private", &owner(), &request).await;
    assert_eq!(first_page.change_id, first.change_id);
    request.manifest_cursor = Some(first_page.next_manifest_cursor.unwrap());
    let push = native
        .push(
            "private",
            &owner(),
            &[upsert("/new", b"new")],
            vec![upload(b"new")],
        )
        .await;
    assert_eq!(
        native
            .post("open", "private", Some(&owner()), &request)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let mut sync = SyncRequest {
        ref_name: "main".into(),
        frontier: initial.frontier.clone(),
        checkout: Some(scope_vcs::SyncCheckout {
            incarnation_id: initial.incarnation_id.unwrap(),
            policy_digest: initial.policy_digest.unwrap(),
            frontier: initial.frontier,
        }),
        snapshot_id: Some(initial.snapshot_id.unwrap()),
        include_objects: false,
    };
    let pinned: SyncResponse = native.ok("sync", "private", &owner(), &sync).await;
    assert_eq!(pinned.change_id, first.change_id);
    assert_eq!(pinned.frontier, sync.frontier);
    assert!(pinned.deltas.is_empty());
    sync.snapshot_id.as_mut().unwrap().push('x');
    assert_eq!(
        native
            .post("sync", "private", Some(&owner()), &sync)
            .await
            .0,
        StatusCode::CONFLICT
    );
    sync.snapshot_id = None;
    let final_page: SyncResponse = native.ok("sync", "private", &owner(), &sync).await;
    assert_eq!(final_page.change_id, Some(push.change_id));
    assert_eq!(final_page.frontier, push.frontier);
    assert_eq!(
        final_page.deltas[&zone("public")].last().unwrap().change_id,
        push.change_id
    );
    native.prune_public().await;
    let stale: SyncResponse = native.ok("sync", "private", &owner(), &sync).await;
    assert!(stale.refresh_required);
    assert!(stale.deltas.is_empty());
    assert!(stale.change_id.is_none());

    request.manifest_cursor = None;
    let first_page: OpenResponse = native.ok("open", "private", &owner(), &request).await;
    request.manifest_cursor = Some(first_page.next_manifest_cursor.unwrap());
    native
        .set_rules(&[("/secret/**", "private"), ("/unused/**", "private")])
        .await;
    assert_eq!(native.frontier().await, push.frontier);
    assert_eq!(
        native
            .post("open", "private", Some(&owner()), &request)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        native
            .post("sync", "private", Some(&owner()), &sync)
            .await
            .0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn unfinished_sync_keeps_its_original_head_across_a_push() {
    let repo = native().await;
    repo.push_public("/one", b"one").await;
    repo.push_public("/two", b"two").await;
    let target = repo.sync("public", &member(), false).await;
    let first = crate::vcs::SYNC_PAGE_SIZE
        .scope(1, repo.sync("public", &member(), false))
        .await;
    assert!(first.has_more);
    assert_eq!(first.frontier[&zone("public")], 1);
    assert!(first.change_id.is_none());
    repo.push_public("/three", b"three").await;
    let request = SyncRequest {
        ref_name: "main".into(),
        frontier: first.frontier,
        snapshot_id: first.snapshot_id,
        include_objects: false,
        checkout: None,
    };
    let last: SyncResponse = repo.ok("sync", "public", &member(), &request).await;
    assert!(!last.has_more);
    assert_eq!(last.snapshot_id, request.snapshot_id);
    assert_eq!(last.change_id, target.change_id);
    assert_eq!(last.frontier, target.frontier);
    assert_eq!(
        last.deltas[&zone("public")],
        target.deltas[&zone("public")][1..]
    );
}
