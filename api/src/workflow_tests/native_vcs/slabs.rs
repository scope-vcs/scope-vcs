use super::*;
use crate::vcs::compaction::{CompactionReport, compact_inline_objects, reclaim_all_orphan_slabs};
use crate::vcs::rotation::rotate_inline_page;
use scope_postgres::db::{NativeInlineReplacement, NativeRotationCursor};
use scope_vcs::{
    OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_HEADER, OBJECT_FRAMES_VERSION_V2, ObjectId,
    ObjectsRequest, decode_object_frames, slab_storage_key,
};

pub(super) type Frames = Vec<(ObjectId, Vec<u8>)>;

pub(super) fn large(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

impl Native {
    pub(super) fn restart_with_writer(&mut self, version: &str) {
        let keys = format!(
            r#"[{{"version":2,"key":"{}"}}]"#,
            BASE64.encode([19_u8; 32])
        );
        let settings = [
            ("SCOPE_NATIVE_VCS_KEYS", keys.as_str()),
            ("SCOPE_NATIVE_VCS_ACTIVE_KEY_VERSION", version),
        ];
        self.state.native_rollout = Arc::new(
            crate::native_rollout::NativeRollout::parse(Some(TEST_REPO_ID), None).unwrap(),
        );
        self.state.vcs_master_keys = Arc::new(
            crate::storage_runtime::native_vcs_key_ring(
                &[7; 32],
                scope_service_runtime::env::fixed(&settings),
            )
            .unwrap(),
        );
        self.app = router(self.state.clone());
    }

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
    let mut native = native().await;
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

    native.restart_with_writer("2");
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
    let mut native = native().await;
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

    native.restart_with_writer("2");
    let rotated = rotate_inline_page(&native.state, &mut NativeRotationCursor::default(), 1, 1024)
        .await
        .unwrap();
    assert_eq!(rotated, 1);
    assert_eq!(
        native.objects("public", &member(), ids.clone()).await,
        before
    );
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

    native.restart_with_writer("1");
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
    let key = slab_storage_key(
        TEST_REPO_ID,
        &incarnation,
        &public,
        &synced.published_slabs[0].slab_id,
    );
    let sealed = native.state.test_object_backend.object(&key).unwrap();
    assert_eq!(scope_vcs::slab_key_version(&sealed).unwrap(), 2);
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
async fn inline_rotation_reports_a_corrupt_row_without_blocking_healthy_objects() {
    let mut native = native().await;
    native.push_public("/first", b"first").await;
    native.push_public("/second", b"second").await;
    let public = zone("public");
    let store = native.state.metadata.native_vcs();
    let original = store
        .inline_objects(TEST_REPO_ID, &public, 2, 1024)
        .await
        .unwrap();
    let incarnation = native.incarnation().await;
    store
        .replace_inline_objects(
            scope_vcs::Incarnation {
                repo_id: TEST_REPO_ID,
                incarnation_id: &incarnation,
            },
            vec![NativeInlineReplacement {
                zone: public.clone(),
                object_id: original[0].0,
                original: original[0].1.clone(),
                replacement: vec![0],
            }],
        )
        .await
        .unwrap();
    native.restart_with_writer("2");
    let mut cursor = NativeRotationCursor::default();
    assert!(
        rotate_inline_page(&native.state, &mut cursor, 2, 1024)
            .await
            .is_err()
    );
    let result = store
        .inline_objects(TEST_REPO_ID, &public, 2, 1024)
        .await
        .unwrap();
    assert_eq!(result[0].1, [0]);
    assert_eq!(scope_vcs::inline_key_version(&result[1].1).unwrap(), 2);
    assert_eq!(
        rotate_inline_page(&native.state, &mut cursor, 2, 1024)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn inline_rotation_resumes_after_restart_and_rejects_stale_batches() {
    let mut native = native().await;
    let files = [b"first".as_slice(), b"second"];
    native
        .push(
            "public",
            &member(),
            &[upsert("/a", files[0]), upsert("/b", files[1])],
            files.iter().map(|bytes| upload(bytes)).collect(),
        )
        .await;
    let store = native.state.metadata.native_vcs();
    let public = zone("public");
    let old = store
        .inline_objects(TEST_REPO_ID, &public, 2, 1024)
        .await
        .unwrap();
    let before = native.sync("public", &member(), true).await;
    let mut legacy = native.state.clone();
    legacy.native_rollout =
        Arc::new(crate::native_rollout::NativeRollout::parse(Some(TEST_REPO_ID), None).unwrap());
    native.restart_with_writer("2");
    let rotated = rotate_inline_page(
        &native.state,
        &mut NativeRotationCursor::default(),
        2,
        old[0].1.len() as u64,
    )
    .await
    .unwrap();
    assert_eq!(rotated, 1);
    let partial = store
        .inline_objects(TEST_REPO_ID, &public, 2, 1024)
        .await
        .unwrap();
    assert_eq!(scope_vcs::inline_key_version(&partial[0].1).unwrap(), 2);
    assert_eq!(partial[1], old[1]);
    assert!(
        rotate_inline_page(&legacy, &mut NativeRotationCursor::default(), 2, 1024)
            .await
            .is_err()
    );

    let incarnation = native.incarnation().await;
    let repo = scope_vcs::Incarnation {
        repo_id: TEST_REPO_ID,
        incarnation_id: &incarnation,
    };
    let stale = old
        .into_iter()
        .map(|(object_id, original)| NativeInlineReplacement {
            zone: public.clone(),
            object_id,
            original,
            replacement: vec![0],
        })
        .collect();
    assert!(store.replace_inline_objects(repo, stale).await.is_err());
    assert_eq!(
        store
            .inline_objects(TEST_REPO_ID, &public, 2, 1024)
            .await
            .unwrap(),
        partial
    );

    native.restart_with_writer("2");
    assert_eq!(native.sync("public", &member(), true).await, before);
    let resumed = rotate_inline_page(&native.state, &mut NativeRotationCursor::default(), 1, 1024)
        .await
        .unwrap();
    assert_eq!(resumed, 1);
    let repeated = rotate_inline_page(&native.state, &mut NativeRotationCursor::default(), 2, 1024)
        .await
        .unwrap();
    assert_eq!(repeated, 0);
    native.restart_with_writer("1");
    assert_eq!(native.sync("public", &member(), true).await, before);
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

async fn replacement_candidate() -> (Native, String) {
    let native = native().await;
    let big = large(300 * 1024, 31);
    native
        .push(
            "public",
            &member(),
            &[upsert("/old.bin", &big), upsert("/live.txt", b"live")],
            vec![upload(&big), upload(b"live")],
        )
        .await;
    let original = native
        .open("public", &member())
        .await
        .published_slabs
        .remove(0);
    native.push_public("/old.bin", b"small").await;
    native.push_public("/next.txt", b"next").await;
    native
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "UPDATE scope_vcs_slabs SET created_at_unix = 1;
         INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id, repack, delete_retired)
         SELECT id, incarnation_id, true, true FROM scope_repositories WHERE id = '{TEST_REPO_ID}'"
        ))
        .await
        .unwrap();
    (native, original.slab_id)
}

#[tokio::test]
async fn native_vcs_slab_replacement_retries_after_upload_and_honors_readers_and_holds() {
    use crate::vcs::{compaction::reclaim_retired_slabs, replacement::replace_one};

    let (mut native, old_id) = replacement_candidate().await;
    native.approve_restore(0).await;
    let state = &native.state;
    let db = state.metadata.admin();
    assert_eq!(native.prune_public().await.objects, 1);
    db.execute_for_tests(
        "CREATE FUNCTION interrupt_swap() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'interrupted swap'; END $$;
         CREATE TRIGGER interrupt BEFORE INSERT ON scope_vcs_retired_slabs
             FOR EACH ROW EXECUTE FUNCTION interrupt_swap()",
    )
    .await
    .unwrap();
    assert!(replace_one(state).await.is_err());
    assert_eq!(state.test_object_backend.object_count(), 2);
    assert_eq!(reclaim_all_orphan_slabs(state, i64::MAX).await.unwrap(), 1);
    assert_eq!(
        native
            .slab_objects("public", &member(), "public", &old_id)
            .await,
        vec![frame(b"live")]
    );
    db.execute_for_tests(
        "DROP TRIGGER interrupt ON scope_vcs_retired_slabs;
         UPDATE scope_vcs_slab_maintenance SET next_run_at = now()",
    )
    .await
    .unwrap();
    replace_one(state).await.unwrap();

    let mut open = native.open("public", &member()).await;
    assert_eq!(open.published_slabs.len(), 1);
    let current = open.published_slabs.remove(0);
    assert_ne!(current.slab_id, old_id);
    assert_eq!(reclaim_all_orphan_slabs(state, i64::MAX).await.unwrap(), 0);
    assert_eq!(reclaim_retired_slabs(state).await.unwrap(), 0);
    for id in [&old_id, &current.slab_id] {
        assert_eq!(
            native.slab_objects("public", &member(), "public", id).await,
            vec![frame(b"live")]
        );
    }
    let store = state.metadata.native_vcs();
    let sync = store
        .published_slabs(
            TEST_REPO_ID,
            open.incarnation_id.as_deref().unwrap(),
            &[zone("public")],
            Some(std::slice::from_ref(&old_id)),
        )
        .await
        .unwrap();
    assert_eq!(sync.len(), 1);
    assert!(sync[0].compressed_bytes > current.compressed_bytes);

    db.execute_for_tests(
        "UPDATE scope_vcs_retired_slabs SET retired_at = now() - interval '25 hours';
         UPDATE scope_vcs_slab_maintenance SET backup_hold = true",
    )
    .await
    .unwrap();
    assert_eq!(reclaim_retired_slabs(state).await.unwrap(), 0);
    assert_eq!(state.test_object_backend.object_count(), 2);
    assert!(!store.claim_slab_deletion(&sync[0], true).await.unwrap());
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET backup_hold = false")
        .await
        .unwrap();
    let approvals = serde_json::to_value(state.native_rollout.backups(1)).unwrap();
    assert_eq!(store.expired_retired_slabs(approvals).await.unwrap(), sync);
    assert!(store.claim_slab_deletion(&sync[0], true).await.unwrap());
    state
        .object_backend
        .delete(&sync[0].object_key)
        .await
        .unwrap();
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET backup_hold = true")
        .await
        .unwrap();
    assert_eq!(
        native.slab("public", &member(), "public", &old_id).await,
        StatusCode::NOT_FOUND
    );
    let pending = store
        .expired_pending_slabs(None, i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(pending[0].object_key, sync[0].object_key);
    assert_eq!(reclaim_all_orphan_slabs(state, i64::MAX).await.unwrap(), 1);
    assert_eq!(state.test_object_backend.object_count(), 1);
    assert_eq!(
        native.slab("public", &member(), "public", &old_id).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(b"live")])
            .await,
        vec![frame(b"live")]
    );
}

#[tokio::test]
async fn native_vcs_slab_replacement_retries_membership_changes_and_halts_on_corruption() {
    let (mut native, old_id) = replacement_candidate().await;
    native.approve_restore(0).await;
    let state = &native.state;
    let store = state.metadata.native_vcs();
    let db = state.metadata.admin();
    let job = store
        .claim_slab_replacement(1, vec![TEST_REPO_ID.into()])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.objects.len(), 2);
    db.execute_for_tests(
        "UPDATE scope_vcs_slab_maintenance SET backup_hold = true, next_run_at = now()",
    )
    .await
    .unwrap();
    assert!(store.finish_slab_replacement(&job, None).await.is_err());
    assert!(
        store
            .claim_slab_replacement(1, vec![TEST_REPO_ID.into()])
            .await
            .unwrap()
            .is_none()
    );
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET backup_hold = false")
        .await
        .unwrap();
    native.prune_public().await;
    assert!(store.finish_slab_replacement(&job, None).await.is_err());
    let retry = store
        .claim_slab_replacement(1, vec![TEST_REPO_ID.into()])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retry.objects.len(), 1);
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET next_run_at = now()")
        .await
        .unwrap();
    let key = &job.source.object_key;
    let original = state.test_object_backend.object(key).unwrap();
    let mut corrupt = original.to_vec();
    corrupt[0] ^= 1;
    state.object_backend.put(key, corrupt.into()).await.unwrap();
    assert!(crate::vcs::replacement::replace_one(state).await.is_err());
    db.execute_for_tests("UPDATE scope_vcs_slab_maintenance SET next_run_at = now()")
        .await
        .unwrap();
    assert!(
        store
            .claim_slab_replacement(1, vec![TEST_REPO_ID.into()])
            .await
            .unwrap()
            .is_none()
    );
    state.object_backend.put(key, original).await.unwrap();
    assert_eq!(
        native
            .slab_objects("public", &member(), "public", &old_id)
            .await,
        vec![frame(b"live")]
    );
}

#[tokio::test]
async fn native_vcs_slab_rotation_keeps_dense_request_only_data_unpublished() {
    use scope_vcs::{MasterKey, SlabReader, derive_zone_kek};

    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&owner(), "draft", "private").await;
    let draft = large(300 * 1024, 47);
    native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/draft.bin", &draft)],
        )
        .await;
    let state = &native.state;
    let store = state.metadata.native_vcs();
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id, target_key_version)
         SELECT id, incarnation_id, 2 FROM scope_repositories WHERE id = '{TEST_REPO_ID}'"
        ))
        .await
        .unwrap();
    assert!(
        store
            .claim_slab_replacement(1, vec![TEST_REPO_ID.into()])
            .await
            .unwrap()
            .is_none()
    );
    let job = store
        .claim_slab_replacement(2, vec![TEST_REPO_ID.into()])
        .await
        .unwrap()
        .unwrap();
    let source = &job.source;
    let zone_key = |master: &MasterKey| {
        derive_zone_kek(
            master,
            &source.repo_id,
            &source.incarnation_id,
            &source.zone,
        )
    };
    let new_master = MasterKey::derive_from_root(&[42; 32], 2);
    let write = crate::vcs::replacement::prepare(
        state,
        &job,
        zone_key(state.vcs_master_keys.active()),
        zone_key(&new_master),
    )
    .await
    .unwrap()
    .unwrap();
    store
        .finish_slab_replacement(&job, Some(&write))
        .await
        .unwrap();
    let stored = store
        .stored_objects(TEST_REPO_ID, &[zone("public")], &[blob_id(&draft)], false)
        .await
        .unwrap();
    let scope_postgres::db::NativeObjectLocation::Slab { object_key, .. } = &stored[0].location
    else {
        panic!("draft lost its slab location")
    };
    let bytes = state.test_object_backend.object(object_key).unwrap();
    let reader = SlabReader::open(&bytes, &zone_key(&new_master)).unwrap();
    assert_eq!(reader.read_object(&blob_id(&draft)).unwrap(), Some(draft));
    for id in [&source.slab_id, &write.slab_id] {
        assert_eq!(
            native.slab("public", &member(), "public", id).await,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn request_publication_during_rotation_keeps_the_new_slab_published() {
    let mut native = native().await;
    native.seed_main().await;
    let request = native
        .start_request_id(&owner(), "rotation", "private")
        .await;
    let bytes = large(300 * 1024, 53);
    native
        .revise_files(("private", &owner()), &request, &[("/publish.bin", &bytes)])
        .await;
    native.restart_with_writer("2");
    let state = &native.state;
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id, target_key_version)
         SELECT id, incarnation_id, 2 FROM scope_repositories WHERE id = '{TEST_REPO_ID}'"
        ))
        .await
        .unwrap();
    let store = state.metadata.native_vcs();
    let job = store
        .claim_slab_replacement(2, vec![TEST_REPO_ID.into()])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.source.max_seq, 0);
    let (status, body) = native.submit_and_merge(&request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    crate::vcs::replacement::complete(state, job).await.unwrap();
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(&bytes)])
            .await,
        vec![frame(&bytes)]
    );
    let report =
        crate::native_integrity::check(&store, TEST_REPO_ID, state.object_backend.as_ref(), |v| {
            state.vcs_master_keys.get(v)
        })
        .await
        .unwrap();
    assert!(report.verified(), "{report:?}");
    assert_eq!(report.retired_by_key[&1], 1);
    assert_eq!(report.slabs_by_key[&2], 1);
}
