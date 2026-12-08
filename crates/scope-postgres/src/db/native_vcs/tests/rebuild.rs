use super::*;
use std::collections::BTreeSet;

#[tokio::test]
async fn native_vcs_rebuild_purges_moved_history_and_records_the_new_policy() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            0,
            vec![upsert("/docs/a.txt", b"a1"), upsert("/keep.txt", b"k")],
        )],
        vec![inline("public", b"a1"), inline("public", b"k")],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit("public", 1, vec![upsert("/docs/a.txt", b"a2")])],
        vec![inline("public", b"a2")],
    ))
    .await
    .unwrap();

    let mut stale = commit(vec![zone_commit("public", 1, Vec::new())], Vec::new());
    stale.policy_digest = "policy-b".into();
    let moved = vcs
        .rebuild_zones(
            stale,
            BTreeMap::from([(zone("public"), vec![path("/docs/a.txt")])]),
        )
        .await
        .unwrap_err();
    assert_eq!(moved.kind, PostgresErrorKind::Conflict);

    let mut rebuild = commit(
        vec![
            zone_commit("public", 2, Vec::new()),
            zone_commit("private", 0, vec![upsert("/docs/a.txt", b"a2")]),
        ],
        vec![inline("private", b"a2")],
    );
    rebuild.policy_digest = "policy-b".into();
    let heads = vcs
        .rebuild_zones(
            rebuild,
            BTreeMap::from([(zone("public"), vec![path("/docs/a.txt")])]),
        )
        .await
        .unwrap();
    assert_eq!(heads, self::heads(&[("private", 1), ("public", 3)]));

    let both = [zone("public"), zone("private")];
    let zone_heads = vcs.zone_heads(REPO, &both).await.unwrap();
    assert_eq!(zone_heads[&zone("public")].history_floor_seq, 2);
    assert_eq!(zone_heads[&zone("private")].history_floor_seq, 0);
    assert!(
        zone_heads
            .values()
            .all(|head| head.policy_digest == "policy-b")
    );
    let frontiers = vcs.zone_frontiers(REPO, &both).await.unwrap();
    let paths = |name: &str| {
        ZoneManifest::decode_canonical(frontiers[&zone(name)].manifest.as_ref().unwrap())
            .unwrap()
            .entries()
            .iter()
            .map(|entry| entry.path.as_str().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(paths("public"), ["/keep.txt"]);
    assert_eq!(paths("private"), ["/docs/a.txt"]);
    let public_paths = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 3, NativeDeltaPageLimit::default())
        .await
        .unwrap()
        .deltas
        .into_iter()
        .flat_map(|delta| delta.ops)
        .map(|op| op.path().as_str().to_string())
        .collect::<BTreeSet<_>>();
    assert_eq!(public_paths, BTreeSet::from(["/keep.txt".to_string()]));
    let ids = [blob_id(b"a1"), blob_id(b"a2"), blob_id(b"k")];
    assert_eq!(
        vcs.published_objects_in(REPO, &both, &ids, None)
            .await
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
        [
            (zone("private"), blob_id(b"a2")),
            (zone("public"), blob_id(b"k")),
        ]
    );
}

#[tokio::test]
async fn native_vcs_commits_refuse_git_backed_repositories() {
    let store = store_with_repo().await;
    store
        .db
        .execute_unprepared("UPDATE scope_repositories SET vcs_backend = 'git'")
        .await
        .unwrap();
    let error = store
        .native_vcs()
        .commit(commit(
            vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a")])],
            vec![inline("public", b"a")],
        ))
        .await
        .unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::Conflict);
    let publication = store
        .db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT count(*) AS frontiers FROM scope_vcs_zone_frontiers".to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(publication.try_get::<i64>("", "frontiers").unwrap(), 0);
}
