use super::*;
use crate::vcs::compaction::{
    CompactionReport, compact_inline_objects, reclaim_all_orphan_slabs, reclaim_orphan_slabs,
};
use scope_postgres::db::{NativeCommit, NativeSlabWrite};
use scope_vcs::{
    ChangeId, OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_HEADER, OBJECT_FRAMES_VERSION_V2,
    ObjectId, ObjectsRequest, decode_object_frames, slab_storage_key,
};

pub(super) type Frames = Vec<(ObjectId, Vec<u8>)>;

pub(super) fn large(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

impl Native {
    async fn framed(
        &self,
        method: &str,
        uri: &str,
        bearer: &str,
        version: u16,
        body: Option<String>,
    ) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(CONTENT_TYPE, "application/json")
            .header(OBJECT_FRAMES_VERSION_HEADER, version.to_string())
            .header(AUTHORIZATION, bearer)
            .body(Body::from(body.unwrap_or_default().into_bytes()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let vary = response.headers().get(axum::http::header::VARY).cloned();
        let body = to_bytes(response.into_body(), 10 * 1024 * 1024)
            .await
            .unwrap()
            .to_vec();
        if status == StatusCode::OK {
            assert_eq!(
                vary.as_ref().and_then(|value| value.to_str().ok()),
                Some(OBJECT_FRAMES_VERSION_HEADER)
            );
            assert_eq!(&body[..4], b"SVOF");
            assert_eq!(&body[4..6], &version.to_le_bytes());
        }
        (status, body)
    }

    pub(super) async fn slab(
        &self,
        view: &str,
        bearer: &str,
        zone: &str,
        slab_id: &str,
    ) -> StatusCode {
        let uri = routes::vcs_slab(view, TEST_REPO_OWNER, TEST_REPO_NAME, zone, slab_id);
        self.framed("GET", &uri, bearer, OBJECT_FRAMES_VERSION_V2, None)
            .await
            .0
    }

    pub(super) async fn slab_objects(
        &self,
        view: &str,
        bearer: &str,
        zone: &str,
        slab_id: &str,
    ) -> Frames {
        let uri = routes::vcs_slab(view, TEST_REPO_OWNER, TEST_REPO_NAME, zone, slab_id);
        let (status, body) = self
            .framed("GET", &uri, bearer, OBJECT_FRAMES_VERSION_V2, None)
            .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        decode_object_frames(&body, u64::MAX).unwrap()
    }

    async fn objects_raw(
        &self,
        view: &str,
        bearer: &str,
        ids: Vec<ObjectId>,
    ) -> (StatusCode, Vec<u8>) {
        let uri = routes::vcs_objects(view, TEST_REPO_OWNER, TEST_REPO_NAME);
        let body = serde_json::to_string(&ObjectsRequest { object_ids: ids }).unwrap();
        self.framed("POST", &uri, bearer, OBJECT_FRAMES_VERSION, Some(body))
            .await
    }

    pub(super) async fn objects(&self, view: &str, bearer: &str, ids: Vec<ObjectId>) -> Frames {
        let (status, body) = self.objects_raw(view, bearer, ids).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        decode_object_frames(&body, u64::MAX).unwrap()
    }
}

pub(super) fn frame(contents: &[u8]) -> (ObjectId, Vec<u8>) {
    (blob_id(contents), contents.to_vec())
}

pub(super) fn sorted(mut frames: Frames) -> Frames {
    frames.sort();
    frames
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
    assert_eq!(served, vec![frame(&public_blob)]);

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
    assert_eq!(owner_private, vec![frame(&private_blob)]);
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
async fn native_vcs_first_native_push_initializes_an_awaiting_repository() {
    let native = native_with(true, RepoLifecycleState::AwaitingFirstPush).await;
    let readme = b"first\n".to_vec();
    let (status, _) = native
        .post("open", "public", Some(&member()), &OpenRequest::head(false))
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
                ..OpenRequest::head(false)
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
            &[upsert("/assets/stale.bin", b"moved")],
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
async fn native_vcs_object_fetches_return_inline_and_slab_objects_in_one_call() {
    let native = native().await;
    let readme = b"inline readme\n".to_vec();
    let big = large(300 * 1024, 21);
    let secret = b"private only\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[
                upsert("/README.md", &readme),
                upsert("/secret/key.txt", &secret),
            ],
            vec![upload(&readme), upload(&secret)],
        )
        .await;
    native
        .push(
            "public",
            &member(),
            &[upsert("/assets/big.bin", &big)],
            vec![upload(&big)],
        )
        .await;
    let unknown = blob_id(b"never stored");
    let fetched = native
        .objects(
            "private",
            &owner(),
            vec![
                blob_id(&readme),
                blob_id(&big),
                blob_id(&secret),
                unknown,
                blob_id(&readme),
            ],
        )
        .await;
    assert_eq!(
        fetched,
        sorted(vec![frame(&readme), frame(&big), frame(&secret)])
    );
    let public = native
        .objects("public", &member(), vec![blob_id(&readme), blob_id(&big)])
        .await;
    assert_eq!(public, sorted(vec![frame(&readme), frame(&big)]));

    let hidden = native
        .objects_raw("public", &member(), vec![blob_id(&secret)])
        .await;
    let missing = native.objects_raw("public", &member(), vec![unknown]).await;
    assert_eq!(hidden.0, StatusCode::OK);
    assert_eq!(hidden, missing);
    assert!(
        decode_object_frames(&hidden.1, u64::MAX)
            .unwrap()
            .is_empty()
    );

    let too_many = (0..=4096_u32)
        .map(|index| blob_id(&index.to_le_bytes()))
        .collect::<Vec<_>>();
    let (status, _) = native.objects_raw("public", &member(), too_many).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = native
        .objects_raw("private", &member(), vec![blob_id(&secret)])
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn native_vcs_compaction_moves_inline_objects_into_slabs_with_identical_reads() {
    let native = native().await;
    let files = [b"one\n".to_vec(), b"two\n".to_vec(), b"three\n".to_vec()];
    native
        .push(
            "public",
            &member(),
            &[
                upsert("/a.txt", &files[0]),
                upsert("/b.txt", &files[1]),
                upsert("/c.txt", &files[2]),
            ],
            files.iter().map(|bytes| upload(bytes)).collect(),
        )
        .await;
    let ids = files.iter().map(|bytes| blob_id(bytes)).collect::<Vec<_>>();
    let before = native.objects("public", &member(), ids.clone()).await;
    assert_eq!(before.len(), 3);
    assert_eq!(native.state.test_object_backend.object_count(), 0);

    let public = zone("public");
    let incarnation = native.incarnation().await;
    let skipped =
        compact_inline_objects(&native.state, TEST_REPO_ID, &incarnation, &public, u64::MAX)
            .await
            .unwrap();
    assert_eq!(skipped, CompactionReport::default());
    let report = compact_inline_objects(&native.state, TEST_REPO_ID, &incarnation, &public, 0)
        .await
        .unwrap();
    assert_eq!(
        report,
        CompactionReport {
            slabs: 1,
            objects: 3
        }
    );
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert!(!native.state.test_object_backend.contains_bytes(b"three\n"));

    assert_eq!(native.objects("public", &member(), ids).await, before);
    let synced = native.sync("public", &member(), true).await;
    assert!(synced.objects.is_empty());
    assert_eq!(synced.published_slabs.len(), 1);
    assert_eq!(
        (
            synced.published_slabs[0].min_seq,
            synced.published_slabs[0].max_seq
        ),
        (1, 1)
    );
    let slab = native
        .slab_objects(
            "public",
            &member(),
            "public",
            &synced.published_slabs[0].slab_id,
        )
        .await;
    assert_eq!(slab, before);
    let again = compact_inline_objects(&native.state, TEST_REPO_ID, &incarnation, &public, 0)
        .await
        .unwrap();
    assert_eq!(again, CompactionReport::default());
}

#[tokio::test]
async fn native_vcs_orphan_slabs_are_reclaimed_with_their_stored_bytes() {
    let native = native().await;
    let big = large(300 * 1024, 33);
    native
        .push(
            "public",
            &member(),
            &[upsert("/assets/big.bin", &big)],
            vec![upload(&big)],
        )
        .await;
    let incarnation = native.incarnation().await;
    let object_key = slab_storage_key(TEST_REPO_ID, &incarnation, &zone("public"), "orphan");
    native
        .state
        .object_backend
        .put(&object_key, axum::body::Bytes::from_static(b"orphan bytes"))
        .await
        .unwrap();
    native
        .state
        .metadata
        .native_vcs()
        .record_pending_slab(&scope_postgres::db::NativePendingSlab {
            repo_id: TEST_REPO_ID.into(),
            incarnation_id: incarnation.clone(),
            zone: zone("public"),
            slab_id: "orphan".into(),
            object_key: object_key.clone(),
        })
        .await
        .unwrap();
    native
        .state
        .metadata
        .native_vcs()
        .commit(NativeCommit {
            repo_id: TEST_REPO_ID.into(),
            incarnation_id: incarnation,
            repo_config: native_config(),
            change_id: ChangeId::random().unwrap(),
            author_id: "owner".into(),
            message: "orphan".into(),
            occurred_at_unix: 1,
            policy_digest: String::new(),
            zones: Vec::new(),
            slabs: vec![NativeSlabWrite {
                zone: zone("public"),
                slab_id: "orphan".into(),
                object_key,
                key_version: 1,
                compressed_bytes: 12,
            }],
            objects: Vec::new(),
            consume_ticket: None,
        })
        .await
        .unwrap();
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
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(b"orphan bytes")
    );
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(&big)])
            .await,
        vec![frame(&big)]
    );
}

#[tokio::test]
async fn native_vcs_slabs_of_a_deleted_repository_are_reclaimed_from_the_ledger() {
    let native = native().await;
    let incarnation = native.incarnation().await;
    let big = large(300 * 1024, 41);
    native
        .push(
            "public",
            &member(),
            &[upsert("/assets/big.bin", &big)],
            vec![upload(&big)],
        )
        .await;
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    let response = api_request(
        native.app.clone(),
        "DELETE",
        "/v1/repos/owner/repo",
        Some(&owner()),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let store = native.state.metadata.native_vcs();
    let ledger = store.list_all_orphan_slabs(i64::MAX, 10).await.unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(
        (
            ledger[0].repo_id.as_str(),
            ledger[0].incarnation_id.as_str()
        ),
        (TEST_REPO_ID, incarnation.as_str())
    );
    assert_eq!(
        ledger[0].object_key,
        slab_storage_key(
            TEST_REPO_ID,
            &incarnation,
            &zone("public"),
            &ledger[0].slab_id
        )
    );
    assert!(
        native
            .state
            .test_object_backend
            .object(&ledger[0].object_key)
            .is_some()
    );
    assert_eq!(reclaim_all_orphan_slabs(&native.state, 0).await.unwrap(), 0);
    assert_eq!(native.state.test_object_backend.object_count(), 1);
    assert_eq!(
        reclaim_all_orphan_slabs(&native.state, i64::MAX)
            .await
            .unwrap(),
        1
    );
    assert_eq!(native.state.test_object_backend.object_count(), 0);
    assert!(
        !native
            .state
            .test_object_backend
            .contains_bytes(&big[..4096])
    );
    assert!(
        store
            .list_all_orphan_slabs(i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn native_vcs_scheduled_compaction_drains_multiple_full_inline_batches() {
    use crate::vcs::compaction::drain_inline_objects;

    let native = native().await;
    let incarnation = native.incarnation().await;
    let mut ops = Vec::new();
    let mut uploads = Vec::new();
    for index in 0..5_usize {
        let bytes = format!("small inline object {index}\n").into_bytes();
        ops.push(upsert(&format!("/docs/item-{index}.txt"), &bytes));
        uploads.push(upload(&bytes));
    }
    native.push("public", &member(), &ops, uploads).await;

    let report = drain_inline_objects(
        &native.state,
        TEST_REPO_ID,
        &incarnation,
        &zone("public"),
        1024 * 1024,
        2,
        64 * 1024 * 1024,
    )
    .await
    .unwrap();
    assert_eq!(report.slabs, 2);
    assert_eq!(report.objects, 4);
    let remaining = native
        .state
        .metadata
        .native_vcs()
        .inline_objects(TEST_REPO_ID, &zone("public"), 10, 64 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
}
