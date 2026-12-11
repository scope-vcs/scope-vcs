use super::{policy::assert_public_reads_hide, requests::README, *};
use crate::{config::NativeHistoryWindow, vcs::compaction::sweep_history};

impl Native {
    pub(super) async fn approve_restore(&mut self, through: u64) {
        let evidence = crate::native_rollout::VerifiedRestore {
            repo_id: TEST_REPO_ID.to_string(),
            incarnation_id: self.incarnation().await,
            writer_version: self.state.vcs_master_keys.active().key_version(),
            evidence: blob_id(b"test backup"),
            archived_through: BTreeMap::from([("public".to_owned(), through)]),
            captured_at_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64,
        };
        self.state.native_rollout = Arc::new(
            crate::native_rollout::NativeRollout::parse(
                Some(TEST_REPO_ID),
                Some(&serde_json::to_string(&[evidence]).unwrap()),
            )
            .unwrap(),
        );
    }
}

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
    let mut native = native().await;
    native.state.native_rollout =
        Arc::new(crate::native_rollout::NativeRollout::parse(Some(TEST_REPO_ID), None).unwrap());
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
    assert_eq!(sweep_history(&native.state, window(true)).await.unwrap(), 0);
    native.approve_restore(1).await;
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
    let db = native.state.metadata.admin();
    db.execute_for_tests(&format!(
        "INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id, backup_hold)
         SELECT id, incarnation_id, true FROM scope_repositories WHERE id = '{TEST_REPO_ID}'"
    ))
    .await
    .unwrap();
    native
        .set_rules(&[("/secret/**", "private"), ("/README.md", "private")])
        .await;
    assert_public_reads_hide(&native, "/README.md", README, None).await;
    assert!(
        store
            .expired_pending_slabs(None, i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET backup_hold=false")
        .await
        .unwrap();
    let pending = store
        .expired_pending_slabs(None, i64::MAX, 10)
        .await
        .unwrap();
    let released = pending
        .iter()
        .find(|p| p.object_key == locations[0].object_key)
        .unwrap();
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET backup_hold=true")
        .await
        .unwrap();
    assert!(
        !store
            .claim_pending_slab_for_reclaim(released, i64::MAX)
            .await
            .unwrap()
    );
    db.execute_for_tests("DELETE FROM scope_vcs_slab_maintenance")
        .await
        .unwrap();
    assert!(
        store
            .claim_pending_slab_for_reclaim(released, i64::MAX)
            .await
            .unwrap()
    );
    db.execute_for_tests(
        "DO $$ BEGIN
           UPDATE scope_vcs_slab_maintenance SET backup_hold=true;
           IF NOT FOUND THEN RAISE EXCEPTION 'cleanup did not create a row for the first hold'; END IF;
         END $$"
    ).await.unwrap();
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
    let mut native = native().await;
    native.state.native_rollout =
        Arc::new(crate::native_rollout::NativeRollout::parse(Some(TEST_REPO_ID), None).unwrap());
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
    native.approve_restore(1).await;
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
