use super::*;

async fn recreate_repository(store: &MetadataStore, incarnation: &str) {
    let config = serde_json::to_string(&repo_config()).unwrap();
    store
        .db
        .execute_unprepared(&format!(
            "INSERT INTO scope_repositories (
                id, owner_handle, name, owner_user_id, publication_state, change_version,
                content_version, repo_config, policy, incarnation_id, vcs_backend
             ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{config}', '{{}}',
                '{incarnation}', 'native');"
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn native_vcs_slab_ledger_survives_repository_deletion_for_reclamation() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let mut pushed = commit(
        vec![zone_commit("public", 0, vec![upsert("/big.bin", b"big")])],
        Vec::new(),
    );
    pushed.slabs = vec![NativeSlabWrite {
        zone: zone("public"),
        slab_id: "live".into(),
        object_key: "vcs/live".into(),
        key_version: 1,
        compressed_bytes: 3,
    }];
    pushed.objects = vec![NativeObjectWrite {
        zone: zone("public"),
        object_id: blob_id(b"big"),
        size_bytes: 3,
        payload: NativeObjectPayload::Slab("live".into()),
    }];
    stage_slab(&vcs, &pushed.slabs[0]).await;
    vcs.commit(pushed).await.unwrap();
    assert!(
        vcs.list_all_orphan_slabs(i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );

    store
        .db
        .execute_unprepared("DELETE FROM scope_repositories WHERE id = 'owner/repo'")
        .await
        .unwrap();
    recreate_repository(&store, "repoi_recreated").await;
    assert!(
        vcs.slab(REPO, "repoi_recreated", &zone("public"), "live")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        vcs.published_slabs(REPO, "repoi_recreated", &[zone("public")], None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(vcs.list_all_orphan_slabs(0, 10).await.unwrap().is_empty());
    let orphans = vcs.list_all_orphan_slabs(i64::MAX, 10).await.unwrap();
    assert_eq!(
        orphans
            .iter()
            .map(|slab| (
                slab.repo_id.as_str(),
                slab.incarnation_id.as_str(),
                slab.slab_id.as_str(),
                slab.object_key.as_str(),
            ))
            .collect::<Vec<_>>(),
        [(REPO, INCARNATION, "live", "vcs/live")]
    );
    assert_eq!(
        vcs.list_orphan_slabs(REPO, i64::MAX).await.unwrap(),
        orphans
    );
    assert!(
        vcs.list_all_orphan_slabs(i64::MAX, 0)
            .await
            .unwrap()
            .is_empty()
    );

    let mut stale = orphans[0].clone();
    stale.incarnation_id = "repoi_recreated".into();
    assert!(!vcs.delete_orphan_slab_row(&stale).await.unwrap());
    assert!(vcs.delete_orphan_slab_row(&orphans[0]).await.unwrap());
    assert!(
        vcs.list_all_orphan_slabs(i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
}
