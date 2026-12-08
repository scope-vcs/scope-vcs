use super::{slabs::large, *};
use scope_vcs::{MergeConflictKind, MergeRequest, MergeResponse};
use std::collections::BTreeSet;

impl Native {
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
        base_zone_seqs: BTreeMap::from([(zone("public"), base)]),
        request_ops: ops,
        uploaded_objects: uploads,
        message: "merge request".into(),
        expected_incarnation_id: None,
    }
}

async fn seed_moved_main(native: &Native, bearer: &str, view: &str) {
    let base = b"line one\nline two\nline three\n".to_vec();
    native
        .push(
            view,
            bearer,
            &[upsert("/docs/a.txt", &base)],
            vec![upload(&base)],
        )
        .await;
    let main = b"LINE ONE\nline two\nline three\n".to_vec();
    native
        .push(
            view,
            bearer,
            &[upsert("/docs/a.txt", &main)],
            vec![upload(&main)],
        )
        .await;
}

#[tokio::test]
async fn native_vcs_merges_touch_only_request_zones_and_preserve_conflicts() {
    let native = native().await;
    let secret = b"private\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/s.txt", &secret)],
            vec![upload(&secret)],
        )
        .await;
    seed_moved_main(&native, &owner(), "private").await;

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
    assert_eq!(refused.merged_paths, 0);
    assert_eq!(refused.conflicts.len(), 1);
    assert_eq!(refused.conflicts[0].path.as_str(), "/docs/a.txt");
    assert_eq!(refused.conflicts[0].kind, MergeConflictKind::Content);
    assert_eq!(refused.frontier, BTreeMap::from([(zone("public"), 3)]));
    let untouched = native.sync("public", &member(), false).await;
    assert_eq!(untouched.frontier, BTreeMap::from([(zone("public"), 3)]));

    let clean_only = merge_request(1, vec![ops[1].clone()], vec![uploads[1].clone()]);
    let (status, partial) = native.merge("public", &member(), &clean_only).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(partial.merged_paths, 1);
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
async fn native_vcs_merges_stage_large_uploads_once_and_drop_them_on_conflict() {
    let native = native().await;
    seed_moved_main(&native, &member(), "public").await;
    let clash = b"uno\nline two\nline three\n".to_vec();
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

#[tokio::test]
async fn native_vcs_concurrent_disjoint_merges_into_one_zone_all_land() {
    let native = native().await;
    seed_moved_main(&native, &member(), "public").await;
    let edited = b"line one\nline two\nLINE THREE\n".to_vec();
    let b = b"bee\n".to_vec();
    let c = b"sea\n".to_vec();
    let requests = [
        merge_request(
            1,
            vec![upsert("/docs/a.txt", &edited)],
            vec![upload(&edited)],
        ),
        merge_request(1, vec![upsert("/docs/b.txt", &b)], vec![upload(&b)]),
        merge_request(1, vec![upsert("/docs/c.txt", &c)], vec![upload(&c)]),
    ];
    let bearer = member();
    let (first, second, third) = tokio::join!(
        native.merge("public", &bearer, &requests[0]),
        native.merge("public", &bearer, &requests[1]),
        native.merge("public", &bearer, &requests[2]),
    );
    let mut change_ids = BTreeSet::new();
    for (status, response) in [first, second, third] {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response.merged_paths, 1);
        assert!(response.conflicts.is_empty());
        change_ids.insert(response.change_id.unwrap());
    }
    assert_eq!(change_ids.len(), 3);

    let open = native.open("public", &member()).await;
    assert_eq!(open.zones[0].head_seq, 5);
    assert_eq!(
        manifest_paths(&open, "public"),
        ["/docs/a.txt", "/docs/b.txt", "/docs/c.txt"]
    );
    let manifest = ZoneManifest::decode_canonical(&open.inline_manifests[&zone("public")]).unwrap();
    let merged = b"LINE ONE\nline two\nLINE THREE\n";
    assert_eq!(
        manifest
            .get(&ScopePath::parse("/docs/a.txt").unwrap())
            .unwrap()
            .object_id,
        blob_id(merged)
    );
}

fn numbered_lines(count: usize, first: &str, last: &str) -> Vec<u8> {
    let mut lines = vec![first.to_string()];
    lines.extend((1..count - 1).map(|index| format!("shared line {index}")));
    lines.push(last.to_string());
    lines
        .iter()
        .flat_map(|line| format!("{line}\n").into_bytes())
        .collect()
}

#[tokio::test]
async fn native_vcs_committed_merges_keep_their_merged_slabs() {
    let native = native().await;
    let base = numbered_lines(20_000, "first", "last");
    let main = numbered_lines(20_000, "FIRST", "last");
    let request = numbered_lines(20_000, "first", "LAST");
    let merged = numbered_lines(20_000, "FIRST", "LAST");
    assert!(merged.len() as u64 > scope_vcs::INLINE_UPLOAD_LIMIT_BYTES);
    for contents in [&base, &main] {
        native
            .push(
                "public",
                &member(),
                &[upsert("/docs/big.txt", contents)],
                vec![upload(contents)],
            )
            .await;
    }
    let before = native.state.test_object_backend.object_count();

    let (status, landed) = native
        .merge(
            "public",
            &member(),
            &merge_request(
                1,
                vec![upsert("/docs/big.txt", &request)],
                vec![upload(&request)],
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(landed.change_id.is_some());
    assert_eq!(landed.frontier, BTreeMap::from([(zone("public"), 3)]));
    assert_eq!(native.state.test_object_backend.object_count(), before + 2);
    let fetched = native
        .objects(
            "public",
            &member(),
            vec![blob_id(&merged), blob_id(&request)],
        )
        .await;
    assert_eq!(fetched.len(), 2);
    assert!(fetched.contains(&(blob_id(&merged), merged)));
    assert!(fetched.contains(&(blob_id(&request), request)));
}

#[tokio::test]
async fn native_vcs_merge_conflicts_never_cite_redacted_history() {
    use scope_domain::repo_config::{HistoryRewriteAction, HistoryRewriteRequest};

    let native = native().await;
    let secret = b"redacted historical public content\n".to_vec();
    let current = b"current public content\n".to_vec();
    for contents in [&secret, &current] {
        native
            .push(
                "private",
                &owner(),
                &[upsert("/docs/leaked.txt", contents)],
                vec![upload(contents)],
            )
            .await;
    }
    native
        .state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.repo_config.history.rewrites = vec![HistoryRewriteRequest {
                path: "/docs/leaked.txt".into(),
                action: HistoryRewriteAction::RedactHistory {
                    to: zone("private"),
                },
            }];
            repo.repo_config.validate().unwrap();
            repo.bump_content_version();
        })
        .await
        .unwrap();

    let probe = b"public probe\n".to_vec();
    let stale_request = merge_request(
        0,
        vec![upsert("/docs/leaked.txt", &probe)],
        vec![upload(&probe)],
    );
    let (status, body) = native
        .post("merge", "public", Some(&member()), &stale_request)
        .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("was rebuilt"), "{text}");
    assert!(!text.contains(&blob_id(&secret).to_hex()), "{text}");

    let rebuilt = native.frontier().await[&zone("public")];
    let updated = b"updated public content\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/leaked.txt", &updated)],
            vec![upload(&updated)],
        )
        .await;
    let request = merge_request(
        rebuilt,
        vec![upsert("/docs/leaked.txt", &probe)],
        vec![upload(&probe)],
    );
    let (status, body) = native
        .post("merge", "public", Some(&member()), &request)
        .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains(&blob_id(&updated).to_hex()), "{text}");
    assert!(!text.contains(&blob_id(&secret).to_hex()), "{text}");
}

#[tokio::test]
async fn native_vcs_merge_rejects_a_stale_repository_incarnation() {
    let native = native().await;
    let initial = b"replacement file\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/README.md", &initial)],
            vec![upload(&initial)],
        )
        .await;
    let mut request = merge_request(
        1,
        vec![DeltaOp::Delete {
            path: ScopePath::parse("/README.md").unwrap(),
        }],
        Vec::new(),
    );
    request.expected_incarnation_id = Some("repoi_stale".into());
    let (status, body) = native
        .post("merge", "public", Some(&member()), &request)
        .await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("recreated"), "{text}");
    assert_eq!(
        manifest_paths(&native.open("public", &member()).await, "public"),
        ["/README.md"]
    );
}

#[tokio::test]
async fn native_vcs_binary_merge_uploads_land_conflict_and_reject_tampering() {
    let native = native().await;
    seed_moved_main(&native, &owner(), "private").await;
    let request_a = b"line one\nline two\nLINE THREE\n".to_vec();
    let request = merge_request(
        1,
        vec![upsert("/docs/a.txt", &request_a)],
        vec![upload(&request_a)],
    );
    let mut tampered = encode_upload(request.clone()).unwrap();
    *tampered.last_mut().unwrap() ^= 1;
    let (status, _) = native
        .post_binary("merge", "public", Some(&member()), tampered)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = native
        .post_upload("merge", "public", &member(), request)
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let merged: MergeResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(merged.merged_paths, 1);
    let clean = b"LINE ONE\nline two\nLINE THREE\n".to_vec();
    let synced = native.sync("public", &member(), true).await;
    assert!(synced.objects.iter().any(|object| object.bytes == clean));

    let conflicting = b"OTHER ONE\nline two\nline three\n".to_vec();
    let (status, body) = native
        .post_upload(
            "merge",
            "public",
            &member(),
            merge_request(
                1,
                vec![upsert("/docs/a.txt", &conflicting)],
                vec![upload(&conflicting)],
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let refused: MergeResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(refused.conflicts.len(), 1);
}
