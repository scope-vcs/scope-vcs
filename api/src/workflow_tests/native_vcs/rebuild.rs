use super::{
    policy::assert_public_reads_hide,
    slabs::{frame, large, sorted},
    *,
};
use scope_vcs::{MergeRequest, MergeResponse};

#[tokio::test]
async fn native_vcs_rebuild_moves_reclassified_paths_into_their_new_zone() {
    let native = native().await;
    let readme = b"# readme\n".to_vec();
    let secret = b"was public, now private\n".to_vec();
    let big = large(300 * 1024, 7);
    native
        .push(
            "private",
            &owner(),
            &[
                upsert("/README.md", &readme),
                upsert("/docs/secret.txt", &secret),
            ],
            vec![upload(&readme), upload(&secret)],
        )
        .await;
    native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/big.bin", &big)],
            vec![upload(&big)],
        )
        .await;
    let before = native.sync("public", &member(), true).await;
    assert!(before.objects.iter().any(|object| object.bytes == secret));
    let slab_id = before.published_slabs[0].slab_id.clone();

    native
        .set_rules(&[
            ("/secret/**", "private"),
            ("/docs/secret.txt", "private"),
            ("/docs/big.bin", "private"),
        ])
        .await;
    assert_public_reads_hide(&native, "/docs/secret.txt", &secret, Some(&slab_id)).await;
    assert_public_reads_hide(&native, "/docs/big.bin", &big, Some(&slab_id)).await;

    let full = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&full, "public"), ["/README.md"]);
    assert_eq!(
        manifest_paths(&full, "private"),
        ["/docs/big.bin", "/docs/secret.txt"]
    );
    let moved = native
        .objects("private", &owner(), vec![blob_id(&secret), blob_id(&big)])
        .await;
    assert_eq!(sorted(moved), sorted(vec![frame(&secret), frame(&big)]));
    let full_open: OpenResponse = native
        .ok(
            "open",
            "private",
            &owner(),
            &OpenRequest {
                ref_name: "main".into(),
                include_history: true,
            },
        )
        .await;
    assert!(
        full_open
            .published_slabs
            .iter()
            .any(|slab| slab.zone == zone("private"))
    );

    let stale = SyncRequest {
        ref_name: "main".into(),
        frontier: before.frontier.clone(),
        include_objects: true,
    };
    let (status, body) = native.post("sync", "public", Some(&member()), &stale).await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("was rebuilt"), "{text}");
    assert!(!text.contains("now private"), "{text}");

    let (status, body) = native
        .post(
            "prepare",
            "public",
            Some(&member()),
            &PrepareRequest {
                expected_zone_seqs: before.frontier.clone(),
                ops: vec![upsert("/README.md", b"stale prepare\n")],
                expected_incarnation_id: None,
            },
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, body) = native
        .post(
            "merge",
            "public",
            Some(&member()),
            &MergeRequest {
                base_zone_seqs: before.frontier.clone(),
                request_ops: vec![upsert("/README.md", b"stale merge\n")],
                uploaded_objects: vec![upload(b"stale merge\n")],
                message: "stale merge".into(),
                expected_incarnation_id: None,
            },
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let public_history: OpenResponse = native
        .ok(
            "open",
            "public",
            &member(),
            &OpenRequest {
                ref_name: "main".into(),
                include_history: true,
            },
        )
        .await;
    assert!(
        public_history
            .published_slabs
            .iter()
            .all(|slab| slab.slab_id != slab_id)
    );

    let rebuilt = native.frontier().await;
    native.open("public", &member()).await;
    assert_eq!(native.frontier().await, rebuilt);

    let edited = b"still private\n".to_vec();
    let applied = native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/secret.txt", &edited)],
            vec![upload(&edited)],
        )
        .await;
    assert_eq!(
        applied.committed_zones.keys().collect::<Vec<_>>(),
        [&zone("private")]
    );
    let merged_readme = b"# readme, merged\n".to_vec();
    let request = MergeRequest {
        base_zone_seqs: BTreeMap::from([(zone("public"), rebuilt[&zone("public")])]),
        request_ops: vec![upsert("/README.md", &merged_readme)],
        uploaded_objects: vec![upload(&merged_readme)],
        message: "merge after rebuild".into(),
        expected_incarnation_id: None,
    };
    let (status, body) = native
        .post("merge", "public", Some(&member()), &request)
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let merged: MergeResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(merged.merged_paths, 1);
    let synced: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                ref_name: "main".into(),
                frontier: BTreeMap::from([(zone("public"), rebuilt[&zone("public")])]),
                include_objects: true,
            },
        )
        .await;
    assert!(
        synced
            .objects
            .iter()
            .any(|object| object.bytes == merged_readme)
    );
}

#[tokio::test]
async fn native_vcs_rebuild_publishes_paths_that_turn_public() {
    let native = native().await;
    let notes = b"private notes, soon public\n".to_vec();
    native
        .push(
            "private",
            &owner(),
            &[upsert("/secret/notes.md", &notes)],
            vec![upload(&notes)],
        )
        .await;
    assert!(manifest_paths(&native.open("public", &member()).await, "public").is_empty());

    native.set_rules(&[]).await;
    let opened = native.open("public", &member()).await;
    assert_eq!(manifest_paths(&opened, "public"), ["/secret/notes.md"]);
    let synced = native.sync("public", &member(), true).await;
    assert!(synced.objects.iter().any(|object| object.bytes == notes));
    let full = native.open("private", &owner()).await;
    assert!(manifest_paths(&full, "private").is_empty());
    let frontier = native.frontier().await;
    assert_eq!(
        frontier,
        BTreeMap::from([(zone("private"), 2), (zone("public"), 1)])
    );
}
