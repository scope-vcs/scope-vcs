use super::*;
use scope_vcs::{ManifestChunking, chunked_manifest_root, manifest_id};
use sea_orm::{DatabaseBackend, Statement};

const FILES: usize = ManifestChunking::DEFAULT.threshold_entries + 904;

fn file(index: usize) -> String {
    format!("/src/f{index:05}.txt")
}

fn retention(keep_seqs: u64, older_than_unix: i64) -> NativeHistoryRetention {
    NativeHistoryRetention {
        keep_seqs,
        older_than_unix,
    }
}

fn slab_write(slab_id: &str) -> NativeSlabWrite {
    NativeSlabWrite {
        zone: zone("public"),
        slab_id: slab_id.into(),
        object_key: format!("vcs/slabs/test/{slab_id}.slab"),
        key_version: 1,
        compressed_bytes: 10,
    }
}

fn pending(slab: &NativeSlabWrite) -> NativePendingSlab {
    NativePendingSlab {
        repo_id: REPO.into(),
        incarnation_id: INCARNATION.into(),
        zone: slab.zone.clone(),
        slab_id: slab.slab_id.clone(),
        object_key: slab.object_key.clone(),
    }
}

fn slab_commit(slab: &NativeSlabWrite, path_name: &str, contents: &[u8]) -> NativeCommit {
    let mut landed = commit(
        vec![zone_commit("public", 0, vec![upsert(path_name, contents)])],
        vec![NativeObjectWrite {
            zone: zone("public"),
            object_id: blob_id(contents),
            size_bytes: contents.len() as u64,
            payload: NativeObjectPayload::Slab(slab.slab_id.clone()),
        }],
    );
    landed.slabs = vec![slab.clone()];
    landed
}

async fn count(store: &MetadataStore, sql: &str) -> i64 {
    store
        .db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.to_string(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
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
async fn native_vcs_chunked_manifests_rewrite_only_dirty_chunks_and_assemble_frontiers() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let ops = (0..FILES)
        .map(|i| upsert(&file(i), format!("{i}").as_bytes()))
        .collect();
    vcs.commit(commit(vec![zone_commit("public", 0, ops)], Vec::new()))
        .await
        .unwrap();
    let versions = || async {
        store
            .db
            .query_all_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT chunk_key, xmin::text AS v FROM scope_vcs_manifest_chunks WHERE zone_id = 'public'".to_string(),
            ))
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.try_get::<String>("", "chunk_key").unwrap(), r.try_get::<String>("", "v").unwrap()))
            .collect::<BTreeMap<_, _>>()
    };
    let before = versions().await;
    assert!(before.len() > 3, "{before:?}");
    assert_eq!(
        count(
            &store,
            "SELECT count(*) AS count FROM scope_vcs_zone_manifests WHERE layout = 'chunked' AND manifest_bytes IS NULL",
        )
        .await,
        1
    );

    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![
                upsert(&file(10), b"changed"),
                DeltaOp::Delete {
                    path: path(&file(11)),
                },
            ],
        )],
        Vec::new(),
    ))
    .await
    .unwrap();
    let after = versions().await;
    let rewritten = before
        .iter()
        .filter(|(k, v)| after.get(*k) != Some(v))
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>();
    assert_eq!(rewritten, [""]);

    let all = vcs
        .all_zone_frontiers(REPO, &[zone("public"), zone("private")])
        .await
        .unwrap();
    let frontier = &all[&zone("public")];
    assert_eq!(all[&zone("private")].manifest, None);
    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")],
        *frontier
    );
    let paths = manifest_paths(frontier);
    assert_eq!(paths.len(), FILES - 1);
    assert!(!paths.contains(&file(11)));
    let bytes = frontier.manifest.as_ref().unwrap();
    assert_eq!(frontier.manifest_id, Some(manifest_id(bytes)));
    assert_eq!(
        ZoneManifest::decode_canonical(bytes)
            .unwrap()
            .get(&path(&file(10)))
            .unwrap()
            .object_id,
        blob_id(b"changed")
    );

    let index = vcs
        .zone_manifest_indexes(REPO, &[zone("public"), zone("private")])
        .await
        .unwrap();
    let public = &index[&zone("public")];
    assert_eq!(public.head_seq, 2);
    assert_eq!(
        public.chunks.iter().map(|c| c.entry_count).sum::<u64>(),
        (FILES - 1) as u64
    );
    assert!(index[&zone("private")].chunks.is_empty());
    let keys = public
        .chunks
        .iter()
        .map(|c| c.key.clone())
        .collect::<Vec<_>>();
    let chunks = vcs
        .zone_manifest_chunks(REPO, &zone("public"), &keys)
        .await
        .unwrap();
    let ids = keys
        .iter()
        .map(|k| manifest_id(&chunks[k]))
        .collect::<Vec<_>>();
    assert_eq!(
        public.chunks.iter().map(|c| c.chunk_id).collect::<Vec<_>>(),
        ids
    );
    let root: String = store
        .db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT manifest_id FROM scope_vcs_zone_manifests WHERE zone_id = 'public'".to_string(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "manifest_id")
        .unwrap();
    assert_eq!(root, chunked_manifest_root(&ids).to_hex());

    for bad_ops in [
        vec![upsert(&format!("{}/nested", file(0)), b"n")],
        vec![upsert("/src", b"shadow")],
        vec![DeltaOp::Delete {
            path: path("/src/missing.txt"),
        }],
    ] {
        let error = vcs
            .commit(commit(vec![zone_commit("public", 2, bad_ops)], Vec::new()))
            .await
            .unwrap_err();
        assert_eq!(error.kind, PostgresErrorKind::InvalidInput, "{error}");
    }
    let removed = paths
        .into_iter()
        .map(|p| DeltaOp::Delete { path: path(&p) })
        .collect();
    vcs.commit(commit(vec![zone_commit("public", 2, removed)], Vec::new()))
        .await
        .unwrap();
    assert!(
        manifest_paths(
            &vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")]
        )
        .is_empty()
    );
    assert_eq!(
        count(
            &store,
            "SELECT count(*) AS count FROM scope_vcs_manifest_chunks"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn native_vcs_history_pruning_advances_floor_drops_objects_and_rejects_stale_merges() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let slab = slab_write("old");
    stage_slab(&vcs, &slab).await;
    let mut first = slab_commit(&slab, "/a.txt", b"v1");
    first.zones[0].ops.push(upsert("/kept.txt", b"kept"));
    first.zones[0].ops.push(upsert("/gone.txt", b"gone"));
    first.objects.push(inline("public", b"kept"));
    first.objects.push(inline("public", b"gone"));
    vcs.commit(first).await.unwrap();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![
                upsert("/a.txt", b"v2"),
                DeltaOp::Delete {
                    path: path("/gone.txt"),
                },
            ],
        )],
        Vec::new(),
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit("public", 2, vec![upsert("/a.txt", b"v3")])],
        Vec::new(),
    ))
    .await
    .unwrap();

    assert_eq!(
        vcs.prune_zone_history(REPO, &zone("public"), retention(1, 0))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        vcs.prune_zone_history(REPO, &zone("public"), retention(8, i64::MAX))
            .await
            .unwrap(),
        None
    );
    assert!(
        vcs.history_prune_candidates(retention(1, 0), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        vcs.history_prune_candidates(retention(1, i64::MAX), 10)
            .await
            .unwrap(),
        vec![(REPO.to_string(), zone("public"))]
    );
    let before = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 3, NativeDeltaPageLimit::default())
        .await
        .unwrap();
    assert_eq!((before.history_floor_seq, before.deltas.len()), (0, 3));
    let hist = vcs
        .merge_history(REPO, &zone("public"), &[path("/a.txt")], 1, 3)
        .await
        .unwrap();
    assert_eq!(hist.history_floor_seq, 0);
    assert_eq!(
        hist.base[&path("/a.txt")].entry.as_ref().unwrap().object_id,
        blob_id(b"v1")
    );

    let pruned = vcs
        .prune_zone_history(REPO, &zone("public"), retention(1, i64::MAX))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pruned,
        NativeHistoryPrune {
            floor_seq: 2,
            path_versions: 3,
            deltas: 2,
            objects: 2
        }
    );
    assert_eq!(
        vcs.prune_zone_history(REPO, &zone("public"), retention(1, i64::MAX))
            .await
            .unwrap(),
        None
    );
    let after = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 3, NativeDeltaPageLimit::default())
        .await
        .unwrap();
    assert_eq!(after.history_floor_seq, 2);
    assert_eq!(
        after.deltas.iter().map(|d| d.zone_seq).collect::<Vec<_>>(),
        [3]
    );
    assert_eq!(
        vcs.merge_history(REPO, &zone("public"), &[path("/a.txt")], 1, 3)
            .await
            .unwrap()
            .history_floor_seq,
        2
    );
    let merge = |base_seq| {
        let mut z = zone_commit("public", 3, vec![upsert("/b.txt", b"b")]);
        z.history_base_seq = Some(base_seq);
        commit(vec![z], Vec::new())
    };
    for base_seq in [1, 2] {
        let error = vcs.commit(merge(base_seq)).await.unwrap_err();
        assert_eq!(error.kind, PostgresErrorKind::Conflict, "{error}");
    }
    let mut reused_pruned = commit(
        vec![zone_commit("public", 3, vec![upsert("/c.txt", b"v1")])],
        Vec::new(),
    );
    reused_pruned.objects.clear();
    assert_eq!(
        vcs.commit(reused_pruned).await.unwrap_err().kind,
        PostgresErrorKind::Conflict
    );
    assert_eq!(
        vcs.list_orphan_slabs(REPO, i64::MAX)
            .await
            .unwrap()
            .iter()
            .map(|s| s.slab_id.as_str())
            .collect::<Vec<_>>(),
        ["old"]
    );
    vcs.commit(merge(3)).await.unwrap();
}

#[tokio::test]
async fn native_vcs_prune_candidates_filter_by_age_before_limit() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let at = |zone_name: &str, head: u64, ts: i64| {
        let mut change = commit(
            vec![zone_commit(
                zone_name,
                head,
                vec![upsert(
                    &format!("/{zone_name}.txt"),
                    format!("{head}").as_bytes(),
                )],
            )],
            Vec::new(),
        );
        change.occurred_at_unix = ts;
        change
    };
    for head in 0..3 {
        vcs.commit(at("public", head, 1_000)).await.unwrap();
    }
    for name in ["active", "busy"] {
        for head in 0..6 {
            vcs.commit(at(name, head, 5_000)).await.unwrap();
        }
    }
    assert_eq!(
        vcs.history_prune_candidates(retention(1, 2_000), 2)
            .await
            .unwrap(),
        vec![(REPO.to_string(), zone("public"))]
    );
    assert_eq!(
        vcs.history_prune_candidates(retention(1, 6_000), 2)
            .await
            .unwrap(),
        vec![
            (REPO.to_string(), zone("active")),
            (REPO.to_string(), zone("busy"))
        ]
    );
}

#[tokio::test]
async fn native_vcs_pending_slabs_fence_reclaim_against_commits_and_expire() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let (claimed, landed, never) = (
        slab_write("claimed"),
        slab_write("landed"),
        slab_write("never"),
    );
    stage_slab(&vcs, &claimed).await;
    stage_slab(&vcs, &landed).await;
    assert!(
        !vcs.claim_pending_slab_for_reclaim(&pending(&claimed), 0)
            .await
            .unwrap()
    );
    assert!(
        vcs.claim_pending_slab_for_reclaim(&pending(&claimed), i64::MAX)
            .await
            .unwrap()
    );
    assert_eq!(
        vcs.commit(slab_commit(&claimed, "/claimed.bin", b"claimed"))
            .await
            .unwrap_err()
            .kind,
        PostgresErrorKind::Conflict
    );
    vcs.record_pending_slab(&pending(&claimed)).await.unwrap();
    assert!(
        vcs.claim_pending_slab_for_reclaim(&pending(&claimed), 0)
            .await
            .unwrap()
    );

    vcs.commit(slab_commit(&landed, "/landed.bin", b"landed"))
        .await
        .unwrap();
    assert!(
        !vcs.claim_pending_slab_for_reclaim(&pending(&landed), i64::MAX)
            .await
            .unwrap()
    );
    assert_eq!(
        vcs.expired_pending_slabs(Some(REPO), i64::MAX, 10)
            .await
            .unwrap(),
        vec![pending(&claimed)]
    );
    assert!(
        vcs.expired_pending_slabs(Some("owner/other"), i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(vcs.delete_pending_slab(&claimed.object_key).await.unwrap());
    assert!(!vcs.delete_pending_slab(&claimed.object_key).await.unwrap());
    assert_eq!(
        vcs.commit(slab_commit(&never, "/never.bin", b"never"))
            .await
            .unwrap_err()
            .kind,
        PostgresErrorKind::Conflict
    );
}
