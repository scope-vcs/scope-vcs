use super::{
    policy::assert_public_reads_hide,
    slabs::{frame, large, sorted},
    *,
};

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
    assert_eq!(
        native
            .objects("public", &member(), vec![blob_id(&big)])
            .await,
        [frame(&big)]
    );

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
        .ok("open", "private", &owner(), &OpenRequest::head(true))
        .await;
    assert!(
        full_open
            .published_slabs
            .iter()
            .any(|slab| slab.zone == zone("private"))
    );

    let mut stale = SyncRequest {
        snapshot_id: None,
        checkout: Some(scope_vcs::SyncCheckout {
            incarnation_id: before.incarnation_id.clone().unwrap(),
            policy_digest: before.policy_digest.clone().unwrap(),
            frontier: before.frontier.clone(),
        }),
        ref_name: "main".into(),
        frontier: before.frontier.clone(),
        include_objects: true,
    };
    let (status, body) = native.post("sync", "public", Some(&member()), &stale).await;
    let text = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("was rebuilt"), "{text}");
    assert!(!text.contains("now private"), "{text}");

    stale.checkout.as_mut().unwrap().policy_digest = full.policy_digest.unwrap();
    assert_eq!(
        native
            .post("sync", "public", Some(&member()), &stale)
            .await
            .0,
        StatusCode::CONFLICT
    );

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
    let public_history: OpenResponse = native
        .ok("open", "public", &member(), &OpenRequest::head(true))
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
    let pushed = native
        .push(
            "public",
            &member(),
            &[upsert("/README.md", &merged_readme)],
            vec![upload(&merged_readme)],
        )
        .await;
    assert_eq!(
        pushed.committed_zones.keys().collect::<Vec<_>>(),
        [&zone("public")]
    );
    let synced: SyncResponse = native
        .ok(
            "sync",
            "public",
            &member(),
            &SyncRequest {
                snapshot_id: None,
                checkout: None,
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
