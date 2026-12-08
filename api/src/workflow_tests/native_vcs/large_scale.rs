use super::{slabs::large, *};
use crate::{
    config::NativeHistoryWindow,
    vcs::{
        compaction::{prune_zone_history, reclaim_all_orphan_slabs, reclaim_orphan_slabs},
        stage_without_commit_for_tests,
    },
};
use scope_vcs::{ManifestChunking, MergeRequest, OpenPage, OpenPages};

const FILES: usize = ManifestChunking::DEFAULT.threshold_entries + 904;

impl Native {
    async fn open_paged(
        &self,
        view: &str,
        bearer: &str,
        max_entries: u32,
    ) -> (OpenResponse, usize) {
        let mut pages = OpenPages::default();
        let mut cursor = None;
        let mut fetched = 0;
        loop {
            let request = OpenRequest {
                manifest_cursor: cursor.take(),
                max_manifest_entries: Some(max_entries),
                ..OpenRequest::head(true)
            };
            let page: OpenResponse = self.ok("open", view, bearer, &request).await;
            assert!(page.inline_manifests.is_empty());
            fetched += 1;
            match pages.push(page).unwrap() {
                OpenPage::More(next) => cursor = Some(next),
                OpenPage::Complete => return (pages.finish().unwrap(), fetched),
                OpenPage::Moved => panic!("manifest moved during a quiet open"),
            }
        }
    }

    async fn pending_slabs(&self) -> usize {
        self.state
            .metadata
            .native_vcs()
            .expired_pending_slabs(Some(TEST_REPO_ID), i64::MAX, 100)
            .await
            .unwrap()
            .len()
    }
}

fn file(index: usize) -> String {
    format!("/src/f{index:05}.rs")
}

async fn seed_large(native: &Native, extra: Option<(&str, &[u8])>) -> Vec<Vec<u8>> {
    let contents = (0..FILES)
        .map(|i| format!("file {i}\n").into_bytes())
        .collect::<Vec<_>>();
    let mut ops = contents
        .iter()
        .enumerate()
        .map(|(i, bytes)| upsert(&file(i), bytes))
        .collect::<Vec<_>>();
    let mut uploads = contents.iter().map(|b| upload(b)).collect::<Vec<_>>();
    if let Some((path, bytes)) = extra {
        ops.push(upsert(path, bytes));
        uploads.push(upload(bytes));
    }
    native.push("private", &owner(), &ops, uploads).await;
    contents
}

#[tokio::test]
async fn native_vcs_paged_open_reassembles_large_chunked_manifests_for_each_view() {
    let native = native().await;
    seed_large(&native, Some(("/secret/key.txt", b"secret\n"))).await;

    for (view, bearer) in [("private", owner()), ("public", member())] {
        let unpaged = native.open(view, &bearer).await;
        let (paged, pages) = native.open_paged(view, &bearer, 1500).await;
        assert!(pages >= 4, "{view} took {pages} pages");
        assert_eq!(paged, unpaged, "{view}");
    }
    assert_eq!(
        manifest_paths(&native.open("public", &member()).await, "public").len(),
        FILES
    );

    let changed = b"changed\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert(&file(7), &changed)],
            vec![upload(&changed)],
        )
        .await;
    let (paged, _) = native.open_paged("public", &member(), 4096).await;
    assert_eq!(paged, native.open("public", &member()).await);

    for (cursor, max_entries) in [("not-a-cursor", Some(10)), ("public:1", None)] {
        let (status, body) = native
            .post(
                "open",
                "public",
                Some(&member()),
                &OpenRequest {
                    manifest_cursor: Some(cursor.into()),
                    max_manifest_entries: max_entries,
                    ..OpenRequest::head(false)
                },
            )
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{}",
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn native_vcs_policy_rebuild_moves_files_out_of_a_chunked_zone() {
    let native = native().await;
    let contents = seed_large(&native, None).await;
    let chunked = native
        .state
        .metadata
        .native_vcs()
        .zone_manifest_indexes(TEST_REPO_ID, &[zone("public")])
        .await
        .unwrap();
    assert!(chunked[&zone("public")].chunks.len() > 1);

    let moved = [3, 2048, FILES - 1];
    let moved_paths = moved.map(file);
    native
        .set_rules(&[
            ("/secret/**", "private"),
            (&moved_paths[0], "private"),
            (&moved_paths[1], "private"),
            (&moved_paths[2], "private"),
        ])
        .await;

    let full = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&full, "private"), moved_paths);
    let public = manifest_paths(&full, "public");
    assert_eq!(public.len(), FILES - moved.len());
    assert!(moved_paths.iter().all(|path| !public.contains(path)));
    let fetched = native
        .objects(
            "private",
            &owner(),
            moved.iter().map(|&i| blob_id(&contents[i])).collect(),
        )
        .await;
    assert_eq!(
        slabs::sorted(fetched),
        slabs::sorted(moved.iter().map(|&i| slabs::frame(&contents[i])).collect())
    );
    assert!(
        manifest_paths(&native.open("public", &member()).await, "public")
            .iter()
            .all(|path| !moved_paths.contains(path))
    );
}

fn assert_clone_again(status: StatusCode, body: &[u8]) {
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(body)
    );
    assert!(
        String::from_utf8_lossy(body).contains("clone again"),
        "{}",
        String::from_utf8_lossy(body)
    );
}

#[tokio::test]
async fn native_vcs_pruned_history_keeps_live_reads_and_sends_stale_clients_to_reclone() {
    let native = native().await;
    for version in [b"v1", b"v2", b"v3"] {
        native
            .push(
                "public",
                &member(),
                &[upsert("/a.txt", version)],
                vec![upload(version)],
            )
            .await;
    }
    let stale_ops = [upsert("/b.txt", b"b")];
    let stale_ticket: PrepareResponse = native
        .ok(
            "prepare",
            "public",
            &member(),
            &PrepareRequest {
                expected_zone_seqs: BTreeMap::from([(zone("public"), 1)]),
                ops: stale_ops.to_vec(),
                expected_incarnation_id: None,
            },
        )
        .await;

    let pruned = prune_zone_history(
        &native.state,
        TEST_REPO_ID,
        &zone("public"),
        NativeHistoryWindow {
            keep_seqs: 1,
            keep_seconds: -3600,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(pruned.floor_seq, 2);

    for known in [0, 1, 2] {
        let request = SyncRequest {
            ref_name: "main".into(),
            frontier: BTreeMap::from([(zone("public"), known)]),
            include_objects: true,
        };
        let (status, body) = native
            .post("sync", "public", Some(&member()), &request)
            .await;
        assert_clone_again(status, &body);
    }
    let current: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                ref_name: "main".into(),
                frontier: BTreeMap::from([(zone("public"), 3)]),
                include_objects: false,
            },
        )
        .await;
    assert_eq!(current.frontier, BTreeMap::from([(zone("public"), 3)]));

    let (status, body) = native
        .post(
            "prepare",
            "public",
            Some(&member()),
            &PrepareRequest {
                expected_zone_seqs: BTreeMap::from([(zone("public"), 2)]),
                ops: stale_ops.to_vec(),
                expected_incarnation_id: None,
            },
        )
        .await;
    assert_clone_again(status, &body);
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            stale_ticket.ticket_id,
            &stale_ops,
            vec![upload(b"b")],
        )
        .await;
    assert_clone_again(status, &body);
    let (status, body) = native
        .post(
            "merge",
            "public",
            Some(&member()),
            &MergeRequest {
                base_zone_seqs: BTreeMap::from([(zone("public"), 1)]),
                request_ops: vec![upsert("/a.txt", b"request")],
                uploaded_objects: vec![upload(b"request")],
                message: "stale merge".into(),
                expected_incarnation_id: None,
            },
        )
        .await;
    assert_clone_again(status, &body);

    let open = native.open("public", &member()).await;
    assert_eq!(manifest_paths(&open, "public"), ["/a.txt"]);
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(b"v3")])
            .await,
        vec![slabs::frame(b"v3")]
    );
    let next = native
        .push("public", &member(), &stale_ops, vec![upload(b"b")])
        .await;
    assert_eq!(next.frontier, BTreeMap::from([(zone("public"), 4)]));
    let synced: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                ref_name: "main".into(),
                frontier: BTreeMap::from([(zone("public"), 3)]),
                include_objects: true,
            },
        )
        .await;
    assert_eq!(synced.frontier, BTreeMap::from([(zone("public"), 4)]));
    assert_eq!(synced.deltas[&zone("public")].len(), 1);
    assert_eq!(synced.deltas[&zone("public")][0].parent_seq, 3);
    assert_eq!(synced.deltas[&zone("public")][0].zone_seq, 4);
}

#[tokio::test]
async fn native_vcs_slabs_uploaded_before_a_crash_are_reclaimed_from_pending_rows() {
    let native = native().await;
    let incarnation = native.incarnation().await;
    let landed = large(300 * 1024, 51);
    native
        .push(
            "public",
            &member(),
            &[upsert("/assets/landed.bin", &landed)],
            vec![upload(&landed)],
        )
        .await;
    assert_eq!(native.pending_slabs().await, 0);
    assert_eq!(native.state.test_object_backend.object_count(), 1);

    let crashed = large(300 * 1024, 52);
    let stage = || {
        stage_without_commit_for_tests(
            &native.state,
            TEST_REPO_ID,
            &incarnation,
            BTreeMap::from([(
                zone("public"),
                BTreeMap::from([(blob_id(&crashed), crashed.clone())]),
            )]),
        )
    };
    assert_eq!(stage().await.unwrap().len(), 1);
    assert_eq!(native.pending_slabs().await, 1);
    assert_eq!(native.state.test_object_backend.object_count(), 2);
    assert_eq!(
        reclaim_orphan_slabs(&native.state, TEST_REPO_ID, 0)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        reclaim_orphan_slabs(&native.state, TEST_REPO_ID, i64::MAX)
            .await
            .unwrap(),
        1
    );
    assert_eq!(native.pending_slabs().await, 0);
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(&crashed[..4096])
    );

    stage().await.unwrap();
    assert_eq!(
        reclaim_all_orphan_slabs(&native.state, i64::MAX)
            .await
            .unwrap(),
        1
    );
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(&landed)])
            .await,
        vec![slabs::frame(&landed)]
    );
}
