use super::{policy::assert_public_reads_hide, requests::README, *};
use crate::{config::NativeHistoryWindow, vcs::compaction::sweep_history};

pub(super) fn window(evict: bool) -> NativeHistoryWindow {
    NativeHistoryWindow {
        archive: true,
        evict,
        keep_seqs: 1,
        keep_seconds: -3600,
    }
}

#[tokio::test]
async fn archived_history_preserves_mixed_changes_request_bases_and_policy_erasure() {
    let native = native().await;
    native.seed_main().await;
    let user = owner();
    let request = native
        .start_request_id(&user, "long-lived", "private")
        .await;
    native
        .revise_files(
            ("private", &user),
            &request,
            &[("/README.md", b"updated\n")],
        )
        .await;
    native.push_public("/docs/new.txt", b"new").await;
    let before = native.sync("public", &member(), true).await;
    let diff = native.changes(&user, &request, "").await;
    let store = native.state.metadata.native_vcs();
    let zones = [zone("public"), zone("private")];
    let export = store
        .export_snapshot(TEST_REPO_ID, &zones, 100)
        .await
        .unwrap();
    assert_eq!(
        sweep_history(&native.state, window(false)).await.unwrap(),
        1
    );
    assert_eq!(
        sweep_history(&native.state, window(false)).await.unwrap(),
        0
    );
    assert_eq!(sweep_history(&native.state, window(true)).await.unwrap(), 1);
    let locations = store
        .history_segments(TEST_REPO_ID, &zones[0], 0, false)
        .await
        .unwrap();
    assert!(locations[0].evicted);
    let coverage = store
        .history_coverage(TEST_REPO_ID, &zones[0])
        .await
        .unwrap();
    assert_eq!(
        (
            coverage.policy_or_legacy_floor,
            coverage.hot_after,
            coverage.archived_through,
            coverage.head
        ),
        (0, 1, 1, 2)
    );
    let after = native.sync("public", &member(), true).await;
    assert_eq!(before.deltas, after.deltas);
    assert_eq!(before.frontier, after.frontier);
    assert!(after.objects.iter().any(|item| item.bytes == README));
    assert_eq!(
        export,
        store
            .export_snapshot(TEST_REPO_ID, &zones, 100)
            .await
            .unwrap()
    );
    assert_eq!(diff, native.changes(&user, &request, "").await);
    let (status, body) = native.submit_and_merge(&request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    native
        .set_rules(&[("/secret/**", "private"), ("/README.md", "private")])
        .await;
    assert_public_reads_hide(&native, "/README.md", README, None).await;
    assert!(
        store
            .history_segments(TEST_REPO_ID, &zones[0], 0, false)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn missing_archive_leaves_live_history_intact() {
    let native = native().await;
    native.push_public("/a.txt", b"old").await;
    native.push_public("/a.txt", b"new").await;
    let public = zone("public");
    let store = native.state.metadata.native_vcs();
    assert_eq!(
        sweep_history(&native.state, window(false)).await.unwrap(),
        1
    );
    let locations = store
        .history_segments(TEST_REPO_ID, &public, 0, true)
        .await
        .unwrap();
    native
        .state
        .object_backend
        .delete(&locations[0].object_key)
        .await
        .unwrap();
    assert!(sweep_history(&native.state, window(true)).await.is_err());
    assert_eq!(
        locations,
        store
            .history_segments(TEST_REPO_ID, &public, 0, true)
            .await
            .unwrap()
    );
    let sync = native.sync("public", &member(), true).await;
    assert_eq!(sync.deltas[&public].len(), 2);
    assert!(sync.objects.iter().any(|item| item.bytes == b"old"));
}
