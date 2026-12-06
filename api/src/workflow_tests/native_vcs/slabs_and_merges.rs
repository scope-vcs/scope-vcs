use super::*;
use scope_vcs::{ConflictKind, MergeRequest, MergeResponse, SlabObjectsResponse};

fn large(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

impl Native {
    async fn slab(&self, view: &str, bearer: &str, zone: &str, slab_id: &str) -> StatusCode {
        let uri = routes::vcs_slab(view, TEST_REPO_OWNER, TEST_REPO_NAME, zone, slab_id);
        self.call("GET", &uri, Some(bearer), None).await.0
    }

    async fn slab_objects(
        &self,
        view: &str,
        bearer: &str,
        zone: &str,
        slab_id: &str,
    ) -> SlabObjectsResponse {
        let uri = routes::vcs_slab(view, TEST_REPO_OWNER, TEST_REPO_NAME, zone, slab_id);
        let (status, body) = self.call("GET", &uri, Some(bearer), None).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }

    async fn merge(
        &self,
        view: &str,
        bearer: &str,
        request: &MergeRequest,
    ) -> (StatusCode, MergeResponse) {
        let (status, body) = self.post("merge", view, Some(bearer), request).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::CONFLICT,
            "{status}: {}",
            String::from_utf8_lossy(&body)
        );
        (status, serde_json::from_slice(&body).unwrap())
    }
}

fn merge_request(base: u64, ops: Vec<DeltaOp>, uploads: Vec<UploadedObject>) -> MergeRequest {
    MergeRequest {
        base_change_id: None,
        base_zone_seqs: BTreeMap::from([(zone("public"), base)]),
        request_ops: ops,
        uploaded_objects: uploads,
        message: "merge request".into(),
    }
}

#[tokio::test]
async fn native_vcs_large_pushes_seal_encrypted_zone_slabs_readable_only_by_zone_readers() {
    let native = native().await;
    let public_blob = large(300 * 1024, 3);
    let private_blob = large(20 * 1024, 7);
    let pushed = native
        .push(
            "private",
            &owner(),
            &[
                upsert("/assets/big.bin", &public_blob),
                upsert("/secret/model.bin", &private_blob),
            ],
            vec![upload(&public_blob), upload(&private_blob)],
        )
        .await;
    assert_eq!(pushed.merged_paths, 2);
    assert_eq!(native.state.test_object_backend.object_count(), 2);
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(&private_blob[..4096])
    );
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(&public_blob[..4096])
    );

    let public_sync = native.sync("public", &member(), true).await;
    assert!(public_sync.objects.is_empty());
    assert_eq!(public_sync.published_slabs.len(), 1);
    let public_slab = public_sync.published_slabs[0].clone();
    assert_eq!(public_slab.zone, zone("public"));
    assert_eq!((public_slab.min_seq, public_slab.max_seq), (1, 1));
    let served = native
        .slab_objects("public", &member(), "public", &public_slab.slab_id)
        .await;
    assert_eq!(served.objects.len(), 1);
    assert_eq!(served.objects[0].bytes, public_blob);

    let full = native.open("private", &owner()).await;
    let private_slab = full
        .published_slabs
        .iter()
        .find(|slab| slab.zone == zone("private"))
        .unwrap()
        .clone();
    let owner_private = native
        .slab_objects("private", &owner(), "private", &private_slab.slab_id)
        .await;
    assert_eq!(owner_private.objects[0].bytes, private_blob);
    for (view, zone_name, slab_id) in [
        ("public", "private", private_slab.slab_id.as_str()),
        ("public", "public", private_slab.slab_id.as_str()),
        ("public", "public", "0000"),
        ("public", "not a zone", public_slab.slab_id.as_str()),
    ] {
        assert_eq!(
            native.slab(view, &member(), zone_name, slab_id).await,
            StatusCode::NOT_FOUND,
            "{view} {zone_name}"
        );
    }
    assert_eq!(
        native
            .slab("private", &member(), "private", &private_slab.slab_id)
            .await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn native_vcs_merges_touch_only_request_zones_and_preserve_conflicts() {
    let native = native().await;
    let base_a = b"line one\nline two\nline three\n".to_vec();
    let secret = b"private\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[
                upsert("/docs/a.txt", &base_a),
                upsert("/secret/s.txt", &secret),
            ],
            vec![upload(&base_a), upload(&secret)],
        )
        .await;
    let main_a = b"LINE ONE\nline two\nline three\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/a.txt", &main_a)],
            vec![upload(&main_a)],
        )
        .await;

    let request_a = b"line one\nline two\nLINE THREE\n".to_vec();
    let new_c = b"new file\n".to_vec();
    let (status, merged) = native
        .merge(
            "public",
            &member(),
            &merge_request(
                1,
                vec![
                    upsert("/docs/a.txt", &request_a),
                    upsert("/docs/c.txt", &new_c),
                ],
                vec![upload(&request_a), upload(&new_c)],
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(merged.merged_paths, 2);
    assert!(merged.conflicts.is_empty());
    assert!(merged.change_id.is_some());
    assert_eq!(merged.frontier, BTreeMap::from([(zone("public"), 3)]));

    let full = native.sync("private", &owner(), true).await;
    assert_eq!(full.frontier[&zone("private")], 1);
    assert_eq!(full.deltas[&zone("private")].len(), 1);
    let clean = b"LINE ONE\nline two\nLINE THREE\n".to_vec();
    assert!(full.objects.iter().any(|object| object.bytes == clean));
    let last = full.deltas[&zone("public")].last().unwrap();
    assert!(last.ops.contains(&upsert("/docs/a.txt", &clean)));

    let conflicting = b"OTHER ONE\nline two\nline three\n".to_vec();
    let other = b"other\n".to_vec();
    let ops = vec![
        upsert("/docs/a.txt", &conflicting),
        upsert("/docs/d.txt", &other),
    ];
    let uploads = vec![upload(&conflicting), upload(&other)];
    let (status, refused) = native
        .merge(
            "public",
            &member(),
            &merge_request(1, ops.clone(), uploads.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused.change_id, None);
    assert_eq!(refused.conflicts.len(), 1);
    assert_eq!(refused.conflicts[0].path.as_str(), "/docs/a.txt");
    assert_eq!(refused.conflicts[0].kind, ConflictKind::Content);
    assert_eq!(refused.frontier, BTreeMap::from([(zone("public"), 3)]));

    let clean_only = merge_request(1, vec![ops[1].clone()], vec![uploads[1].clone()]);
    let (status, partial) = native.merge("public", &member(), &clean_only).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(partial.merged_paths, 1);
    assert!(partial.conflicts.is_empty());
    assert_eq!(partial.frontier, BTreeMap::from([(zone("public"), 4)]));
    let after = native.sync("private", &owner(), false).await;
    assert_eq!(after.frontier[&zone("private")], 1);
    let latest = after.deltas[&zone("public")].last().unwrap();
    assert_eq!(latest.ops, vec![upsert("/docs/d.txt", &other)]);

    let (status, body) = native
        .post(
            "merge",
            "public",
            Some(&member()),
            &merge_request(1, vec![upsert("/secret/s.txt", b"x")], vec![upload(b"x")]),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, unchanged) = native
        .merge(
            "public",
            &member(),
            &merge_request(3, vec![upsert("/docs/d.txt", &other)], Vec::new()),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((unchanged.change_id, unchanged.merged_paths), (None, 0));
}

#[tokio::test]
async fn native_vcs_first_native_push_initializes_an_awaiting_repository() {
    let native = native_with(true, RepoLifecycleState::AwaitingFirstPush).await;
    let readme = b"first\n".to_vec();
    let (status, _) = native
        .post(
            "open",
            "public",
            Some(&member()),
            &OpenRequest {
                ref_name: "main".into(),
                include_history: false,
            },
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let pushed = native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &readme)],
            vec![upload(&readme)],
        )
        .await;
    assert_eq!(pushed.frontier[&zone("public")], 1);
    let opened = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&opened, "public"), ["/README.md"]);
    let member_open = native.open("public", &member()).await;
    assert_eq!(manifest_paths(&member_open, "public"), ["/README.md"]);
    let member_sync = native.sync("public", &member(), true).await;
    assert_eq!(member_sync.frontier[&zone("public")], 1);
    assert!(
        member_sync
            .objects
            .iter()
            .any(|object| object.bytes == readme)
    );
    let (status, _) = native
        .post(
            "open",
            "private",
            Some(&owner()),
            &OpenRequest {
                ref_name: "feature".into(),
                include_history: false,
            },
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn native_vcs_stale_slab_sized_apply_leaves_no_uncommitted_slabs() {
    let native = native().await;
    let first = large(300 * 1024, 5);
    native
        .push(
            "public",
            &member(),
            &[upsert("/assets/first.bin", &first)],
            vec![upload(&first)],
        )
        .await;
    assert_eq!(native.state.test_object_backend.object_count(), 1);

    let stale_blob = large(300 * 1024, 9);
    let ops = [upsert("/assets/stale.bin", &stale_blob)];
    let stale = native.prepare("public", &member(), &ops).await;
    native
        .push(
            "public",
            &member(),
            &[upsert("/docs/moved.txt", b"moved")],
            vec![upload(b"moved")],
        )
        .await;
    let (status, body) = native
        .apply_raw(
            "public",
            &member(),
            stale.ticket_id,
            &ops,
            vec![upload(&stale_blob)],
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(&stale_blob[..4096])
    );
}

#[tokio::test]
async fn native_vcs_merges_stage_large_uploads_once_and_drop_them_on_conflict() {
    let native = native().await;
    let base = b"one\ntwo\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/docs/a.txt", &base)],
            vec![upload(&base)],
        )
        .await;
    let main = b"ONE\ntwo\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/docs/a.txt", &main)],
            vec![upload(&main)],
        )
        .await;
    let clash = b"uno\ntwo\n".to_vec();
    let big = large(300 * 1024, 13);
    let ops = vec![
        upsert("/assets/big.bin", &big),
        upsert("/docs/a.txt", &clash),
    ];
    let (status, refused) = native
        .merge(
            "public",
            &member(),
            &merge_request(1, ops, vec![upload(&big), upload(&clash)]),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused.conflicts.len(), 1);
    assert_eq!(native.state.test_object_backend.object_count(), 0);

    let (status, landed) = native
        .merge(
            "public",
            &member(),
            &merge_request(1, vec![upsert("/assets/big.bin", &big)], vec![upload(&big)]),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(landed.merged_paths, 1);
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.published_slabs.len(), 1);
    assert_eq!(synced.published_slabs[0].min_seq, 3);
}
