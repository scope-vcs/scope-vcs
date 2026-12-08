use super::*;

async fn seeded(vcs: &NativeVcsStore) {
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            0,
            vec![upsert("/README.md", b"r"), upsert("/lib/a.txt", b"a")],
        )],
        vec![inline("public", b"r"), inline("public", b"a")],
    ))
    .await
    .unwrap();
}

fn manifest_paths(frontier: &NativeZoneFrontier) -> Vec<String> {
    ZoneManifest::decode_canonical(frontier.manifest.as_ref().unwrap())
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.path.as_str().to_string())
        .collect()
}

#[tokio::test]
async fn native_vcs_disjoint_stale_commits_rebase_onto_the_zone_head() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    seeded(&vcs).await;
    let first = vcs
        .commit(commit(
            vec![zone_commit("public", 1, vec![upsert("/docs/x.md", b"x")])],
            vec![inline("public", b"x")],
        ))
        .await
        .unwrap();
    assert_eq!(first, heads(&[("public", 2)]));
    let rebased = vcs
        .commit(commit(
            vec![zone_commit(
                "public",
                1,
                vec![upsert("/src/y.rs", b"y"), delete("/README.md")],
            )],
            vec![inline("public", b"y")],
        ))
        .await
        .unwrap();
    assert_eq!(
        rebased,
        BTreeMap::from([(
            zone("public"),
            CommittedZone {
                parent_seq: 2,
                zone_seq: 3
            }
        )])
    );
    let frontier = &vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")];
    assert_eq!(frontier.head_seq, 3);
    assert_eq!(
        manifest_paths(frontier),
        ["/docs/x.md", "/lib/a.txt", "/src/y.rs"]
    );
    let deltas = vcs
        .zone_deltas_after(REPO, &zone("public"), 1, 3, NativeDeltaPageLimit::default())
        .await
        .unwrap()
        .deltas;
    assert_eq!(
        deltas
            .iter()
            .map(|delta| (delta.parent_seq, delta.zone_seq))
            .collect::<Vec<_>>(),
        [(1, 2), (2, 3)]
    );
    let versions = vcs
        .path_versions_at(REPO, &zone("public"), &[path("/README.md")], 3)
        .await
        .unwrap();
    assert_eq!(versions[&path("/README.md")].last_seq, 3);
    assert_eq!(versions[&path("/README.md")].entry, None);
}

#[tokio::test]
async fn native_vcs_overlapping_stale_commits_still_conflict() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    seeded(&vcs).await;
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![upsert("/lib/a.txt", b"a2"), upsert("/docs/new/x.md", b"x")],
        )],
        vec![inline("public", b"a2"), inline("public", b"x")],
    ))
    .await
    .unwrap();
    for (ops, objects) in [
        (
            vec![upsert("/lib/a.txt", b"a3")],
            vec![inline("public", b"a3")],
        ),
        (vec![delete("/lib/a.txt")], Vec::new()),
        (vec![upsert("/docs", b"d")], vec![inline("public", b"d")]),
        (
            vec![upsert("/docs/new", b"n")],
            vec![inline("public", b"n")],
        ),
        (
            vec![upsert("/docs/new/x.md/inner", b"i")],
            vec![inline("public", b"i")],
        ),
    ] {
        let error = vcs
            .commit(commit(vec![zone_commit("public", 1, ops.clone())], objects))
            .await
            .unwrap_err();
        assert_eq!(error.kind, PostgresErrorKind::Conflict, "{ops:?}");
        assert!(error.to_string().contains("moved to sequence 2"), "{error}");
    }
    let ahead = vcs
        .commit(commit(
            vec![zone_commit("public", 5, vec![upsert("/z.txt", b"z")])],
            vec![inline("public", b"z")],
        ))
        .await
        .unwrap_err();
    assert_eq!(ahead.kind, PostgresErrorKind::Conflict);
    let sibling = vcs
        .commit(commit(
            vec![zone_commit(
                "public",
                1,
                vec![upsert("/docs/newer.md", b"s")],
            )],
            vec![inline("public", b"s")],
        ))
        .await
        .unwrap();
    assert_eq!(sibling, heads(&[("public", 3)]));
}

#[tokio::test]
async fn native_vcs_inline_objects_move_into_slabs_and_orphan_slabs_are_reclaimed() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    seeded(&vcs).await;
    let inline_objects = vcs
        .inline_objects(REPO, &zone("public"), 10, 1024)
        .await
        .unwrap();
    assert_eq!(inline_objects.len(), 2);
    assert_eq!(
        vcs.inline_objects(REPO, &zone("public"), 1, 1024)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        vcs.inline_objects(REPO, &zone("public"), 10, 0)
            .await
            .unwrap()
            .len(),
        1
    );
    let ids = inline_objects.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    let slab = NativeSlabWrite {
        zone: zone("public"),
        slab_id: "compacted".into(),
        object_key: "vcs/compacted".into(),
        key_version: 1,
        compressed_bytes: 64,
    };
    stage_slab(&vcs, &slab).await;
    vcs.move_inline_objects_to_slab(REPO, INCARNATION, &slab, &ids)
        .await
        .unwrap();
    assert!(
        vcs.inline_objects(REPO, &zone("public"), 10, 1024)
            .await
            .unwrap()
            .is_empty()
    );
    let objects = vcs
        .published_objects(REPO, &[zone("public")], &ids)
        .await
        .unwrap();
    assert!(objects.iter().all(|object| object.location
        == NativeObjectLocation::Slab {
            slab_id: "compacted".into(),
            object_key: "vcs/compacted".into(),
        }));
    let record = vcs
        .slab(REPO, INCARNATION, &zone("public"), "compacted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((record.min_seq, record.max_seq), (1, 1));
    let again = NativeSlabWrite {
        slab_id: "again".into(),
        ..slab.clone()
    };
    let conflict = vcs
        .move_inline_objects_to_slab(REPO, INCARNATION, &again, &ids)
        .await
        .unwrap_err();
    assert_eq!(conflict.kind, PostgresErrorKind::Conflict);
    assert!(
        vcs.slab(REPO, INCARNATION, &zone("public"), "again")
            .await
            .unwrap()
            .is_none()
    );

    let mut orphaned = commit(Vec::new(), Vec::new());
    orphaned.slabs = vec![NativeSlabWrite {
        slab_id: "orphan".into(),
        object_key: "vcs/orphan".into(),
        ..slab
    }];
    stage_slab(&vcs, &orphaned.slabs[0]).await;
    vcs.commit(orphaned).await.unwrap();
    assert!(vcs.list_orphan_slabs(REPO, 0).await.unwrap().is_empty());
    let orphans = vcs.list_orphan_slabs(REPO, i64::MAX).await.unwrap();
    assert_eq!(
        orphans
            .iter()
            .map(|slab| (slab.slab_id.as_str(), slab.object_key.as_str()))
            .collect::<Vec<_>>(),
        [("orphan", "vcs/orphan")]
    );
    assert!(
        vcs.slab(REPO, INCARNATION, &zone("public"), "orphan")
            .await
            .unwrap()
            .is_none()
    );
    assert!(vcs.delete_orphan_slab_row(&orphans[0]).await.unwrap());
    assert!(!vcs.delete_orphan_slab_row(&orphans[0]).await.unwrap());
    let compacted = vcs
        .slab(REPO, INCARNATION, &zone("public"), "compacted")
        .await
        .unwrap()
        .unwrap();
    assert!(!vcs.delete_orphan_slab_row(&compacted).await.unwrap());
    assert!(
        vcs.slab(REPO, INCARNATION, &zone("public"), "orphan")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        vcs.slab(REPO, INCARNATION, &zone("public"), "compacted")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn native_vcs_objects_cannot_reference_unpublished_slabs() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let mut dangling = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.bin", b"a")])],
        Vec::new(),
    );
    dangling.objects = vec![NativeObjectWrite {
        zone: zone("public"),
        object_id: blob_id(b"a"),
        size_bytes: 1,
        payload: NativeObjectPayload::Slab("missing".into()),
    }];
    assert!(vcs.commit(dangling).await.is_err());
    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")].head_seq,
        0
    );
}
