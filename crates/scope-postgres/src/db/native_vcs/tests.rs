use super::*;
use crate::{
    db::{
        MetadataStore, NativeAuthorFilter, NativeChangeQuery, NativeChangeWindow,
        NativeHistoryRetention, NativeVcsStore, migration_tests::migrated_store,
    },
    error::PostgresErrorKind,
};
use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ViewId,
    views::ZoneId,
};
use scope_vcs::{ChangeId, CommittedZone, DeltaOp, FileMode, ZoneManifest, blob_id};
use sea_orm::ConnectionTrait;
use std::collections::BTreeMap;

const REPO: &str = "owner/repo";

const INCARNATION: &str = "repoi_native";

fn repo_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".into(),
        zone: zone("private"),
    }];
    config
}

async fn store_with_repo() -> MetadataStore {
    let store = migrated_store();
    let config = serde_json::to_string(&repo_config()).unwrap();
    store
        .db
        .execute_unprepared(&format!(
            "INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('owner', 'owner', 'owner@example.test', TRUE);
             INSERT INTO scope_repositories (
                id, owner_handle, name, owner_user_id, publication_state, change_version,
                content_version, repo_config, policy, incarnation_id, vcs_backend
             ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{config}', '{{}}',
                '{INCARNATION}', 'native');"
        ))
        .await
        .unwrap();
    store
}

fn heads(entries: &[(&str, u64)]) -> BTreeMap<ZoneId, CommittedZone> {
    entries
        .iter()
        .map(|(name, seq)| {
            let committed = CommittedZone {
                parent_seq: seq - 1,
                zone_seq: *seq,
            };
            (zone(name), committed)
        })
        .collect()
}

fn zone(raw: &str) -> ZoneId {
    ZoneId::parse(raw).unwrap()
}

fn path(raw: &str) -> ScopePath {
    ScopePath::parse(raw).unwrap()
}

fn upsert(raw: &str, contents: &[u8]) -> DeltaOp {
    DeltaOp::Upsert {
        path: path(raw),
        mode: FileMode::Regular,
        object_id: blob_id(contents),
        size_bytes: contents.len() as u64,
    }
}

fn inline(zone_name: &str, contents: &[u8]) -> NativeObjectWrite {
    NativeObjectWrite {
        zone: zone(zone_name),
        object_id: blob_id(contents),
        size_bytes: contents.len() as u64,
        payload: NativeObjectPayload::Inline(contents.to_vec()),
    }
}

fn commit(zones: Vec<NativeZoneCommit>, mut objects: Vec<NativeObjectWrite>) -> NativeCommit {
    let supplied = objects
        .iter()
        .map(|object| (object.zone.clone(), object.object_id))
        .collect::<std::collections::BTreeSet<_>>();
    for zone in &zones {
        for op in &zone.ops {
            if let DeltaOp::Upsert {
                object_id,
                size_bytes,
                ..
            } = op
                && !supplied.contains(&(zone.zone.clone(), *object_id))
            {
                objects.push(NativeObjectWrite {
                    zone: zone.zone.clone(),
                    object_id: *object_id,
                    size_bytes: *size_bytes,
                    payload: NativeObjectPayload::Inline(object_id.to_hex().into_bytes()),
                });
            }
        }
    }
    NativeCommit {
        repo_id: REPO.into(),
        incarnation_id: INCARNATION.into(),
        repo_config: repo_config(),
        change_id: ChangeId::random().unwrap(),
        author_id: "owner".into(),
        message: "change".into(),
        occurred_at_unix: 1_700_000_000,
        policy_digest: "policy-a".into(),
        zones,
        slabs: Vec::new(),
        objects,
        consume_ticket: None,
    }
}

fn zone_commit(name: &str, expected_head: u64, ops: Vec<DeltaOp>) -> NativeZoneCommit {
    NativeZoneCommit {
        zone: zone(name),
        expected_head,
        history_base_seq: None,
        ops,
    }
}

#[tokio::test]
async fn native_vcs_commits_advance_each_zone_and_track_last_modified_paths() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let heads = vcs
        .commit(commit(
            vec![
                zone_commit("public", 0, vec![upsert("/a.txt", b"a1")]),
                zone_commit("private", 0, vec![upsert("/secret.txt", b"s1")]),
            ],
            vec![inline("public", b"a1"), inline("private", b"s1")],
        ))
        .await
        .unwrap();
    assert_eq!(heads, self::heads(&[("private", 1), ("public", 1)]));
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![
                upsert("/b.txt", b"b1"),
                DeltaOp::Delete {
                    path: path("/a.txt"),
                },
            ],
        )],
        vec![inline("public", b"b1")],
    ))
    .await
    .unwrap();

    let frontiers = vcs
        .zone_frontiers(REPO, &[zone("public"), zone("private"), zone("other")])
        .await
        .unwrap();
    assert_eq!(frontiers[&zone("public")].head_seq, 2);
    assert_eq!(frontiers[&zone("private")].head_seq, 1);
    assert_eq!(frontiers[&zone("other")].head_seq, 0);
    let manifest =
        ZoneManifest::decode_canonical(frontiers[&zone("public")].manifest.as_ref().unwrap())
            .unwrap();
    assert_eq!(
        manifest
            .entries()
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        ["/b.txt"]
    );

    let deltas = vcs
        .zone_deltas_after(REPO, &zone("public"), 1, 2, NativeDeltaPageLimit::default())
        .await
        .unwrap()
        .deltas;
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].zone_seq, 2);
    assert_eq!(deltas[0].ops.len(), 2);

    let states = vcs
        .path_versions_at(
            REPO,
            &zone("public"),
            &[path("/a.txt"), path("/b.txt"), path("/c")],
            2,
        )
        .await
        .unwrap();
    assert_eq!(states[&path("/a.txt")].last_seq, 2);
    assert_eq!(states[&path("/a.txt")].entry, None);
    assert_eq!(
        states[&path("/b.txt")].entry.as_ref().unwrap().object_id,
        blob_id(b"b1")
    );
    assert!(!states.contains_key(&path("/c")));
    let before = vcs
        .path_versions_at(REPO, &zone("public"), &[path("/a.txt"), path("/b.txt")], 1)
        .await
        .unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[&path("/a.txt")].last_seq, 1);
    assert_eq!(
        before[&path("/a.txt")].entry.as_ref().unwrap().object_id,
        blob_id(b"a1")
    );

    let present = vcs
        .published_objects_in(
            REPO,
            &[zone("public")],
            &[blob_id(b"a1"), blob_id(b"s1")],
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        present,
        BTreeMap::from([((zone("public"), blob_id(b"a1")), 2)])
    );
    let objects = vcs
        .published_objects(REPO, &[zone("private")], &[blob_id(b"s1")])
        .await
        .unwrap();
    assert_eq!(objects[0].location, NativeObjectLocation::Inline);
    let wanted = [
        (zone("private"), blob_id(b"s1")),
        (zone("public"), blob_id(b"s1")),
    ];
    assert_eq!(
        vcs.inline_object_bytes(REPO, &wanted).await.unwrap(),
        BTreeMap::from([((zone("private"), blob_id(b"s1")), b"s1".to_vec())])
    );
    assert!(
        vcs.latest_change(REPO, &[zone("private")])
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn native_vcs_rejects_stale_heads_and_missing_deletes() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    ))
    .await
    .unwrap();
    let stale = vcs
        .commit(commit(
            vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a2")])],
            vec![inline("public", b"a2")],
        ))
        .await
        .unwrap_err();
    assert_eq!(stale.kind, PostgresErrorKind::Conflict);
    let missing_delete = vcs
        .commit(commit(
            vec![zone_commit(
                "public",
                1,
                vec![DeltaOp::Delete { path: path("/z") }],
            )],
            Vec::new(),
        ))
        .await
        .unwrap_err();
    assert_eq!(missing_delete.kind, PostgresErrorKind::InvalidInput);
}

#[tokio::test]
async fn native_vcs_upload_tickets_are_consumed_once() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let ticket = NativeUploadTicket {
        ticket_id: "ticket-1".into(),
        repo_id: REPO.into(),
        view: ViewId::parse("public").unwrap(),
        author_id: "owner".into(),
        incarnation_id: INCARNATION.into(),
        policy_digest: "policy-a".into(),
        expected_zone_seqs: BTreeMap::from([(zone("public"), 0)]),
        expires_at_unix: 2_000_000_000,
    };
    vcs.insert_upload_ticket(&ticket, 1_700_000_000)
        .await
        .unwrap();
    assert_eq!(vcs.upload_ticket("ticket-1").await.unwrap(), Some(ticket));
    let mut first = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    first.consume_ticket = Some("ticket-1".into());
    vcs.commit(first.clone()).await.unwrap();
    assert_eq!(vcs.upload_ticket("ticket-1").await.unwrap(), None);
    first.zones[0].expected_head = 1;
    first.change_id = ChangeId::random().unwrap();
    let reused = vcs.commit(first).await.unwrap_err();
    assert_eq!(reused.kind, PostgresErrorKind::Conflict);
    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")].head_seq,
        1
    );
}

async fn assert_overlap_rejected(vcs: &NativeVcsStore, attempt: NativeCommit) {
    let error = vcs.commit(attempt).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::InvalidInput);
    assert_eq!(
        error.to_string(),
        "path overlaps with an existing repository path"
    );
    assert!(!error.to_string().contains("private"));
}

#[tokio::test]
async fn native_vcs_rejects_cross_zone_path_overlaps_without_leaking_or_corrupting() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit(
            "private",
            0,
            vec![upsert("/docs/private.txt", b"p1")],
        )],
        vec![inline("private", b"p1")],
    ))
    .await
    .unwrap();
    assert_overlap_rejected(
        &vcs,
        commit(
            vec![zone_commit("public", 0, vec![upsert("/docs", b"d1")])],
            vec![inline("public", b"d1")],
        ),
    )
    .await;
    assert_overlap_rejected(
        &vcs,
        commit(
            vec![zone_commit(
                "public",
                0,
                vec![upsert("/docs/private.txt", b"d2")],
            )],
            vec![inline("public", b"d2")],
        ),
    )
    .await;
    assert_overlap_rejected(
        &vcs,
        commit(
            vec![
                zone_commit("public", 0, vec![upsert("/shared", b"s1")]),
                zone_commit("other", 0, vec![upsert("/shared/inner.txt", b"s2")]),
            ],
            vec![inline("public", b"s1"), inline("other", b"s2")],
        ),
    )
    .await;
    let frontiers = vcs
        .zone_frontiers(REPO, &[zone("public"), zone("private"), zone("other")])
        .await
        .unwrap();
    assert_eq!(frontiers[&zone("public")].head_seq, 0);
    assert_eq!(frontiers[&zone("other")].head_seq, 0);
    assert_eq!(frontiers[&zone("private")].head_seq, 1);
    let states = vcs
        .path_versions_at(REPO, &zone("public"), &[path("/docs"), path("/shared")], 9)
        .await
        .unwrap();
    assert!(states.is_empty());
    let private = vcs
        .path_versions_at(REPO, &zone("private"), &[path("/docs/private.txt")], 9)
        .await
        .unwrap();
    assert!(private[&path("/docs/private.txt")].entry.is_some());
}

async fn other_zones(vcs: &NativeVcsStore, zones: &[ZoneId]) -> Vec<(String, bool)> {
    vcs.changes(NativeChangeQuery {
        repo_id: REPO,
        zones,
        window: NativeChangeWindow::Before(None),
        search: None,
        redacted_message: None,
        author: NativeAuthorFilter::All,
        limit: 10,
    })
    .await
    .unwrap()
    .into_iter()
    .map(|change| (change.message, change.other_zones))
    .collect()
}

fn named(mut commit: NativeCommit, message: &str) -> NativeCommit {
    commit.message = message.into();
    commit
}

async fn mixed_history(vcs: &NativeVcsStore) {
    let mixed = commit(
        vec![
            zone_commit("public", 0, vec![upsert("/README.md", b"r1")]),
            zone_commit("private", 0, vec![upsert("/secret/plan.txt", b"p1")]),
        ],
        Vec::new(),
    );
    vcs.commit(named(mixed, "mixed")).await.unwrap();
    let public = commit(
        vec![zone_commit("public", 1, vec![upsert("/docs.md", b"d1")])],
        Vec::new(),
    );
    vcs.commit(named(public, "public")).await.unwrap();
}

#[tokio::test]
async fn native_vcs_mixed_changes_stay_redacted_after_sibling_history_is_pruned() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    mixed_history(vcs).await;
    let private = commit(
        vec![zone_commit(
            "private",
            1,
            vec![upsert("/secret/plan.txt", b"p2")],
        )],
        Vec::new(),
    );
    vcs.commit(named(private, "private")).await.unwrap();
    let public = [zone("public")];
    let both = [zone("public"), zone("private")];
    let expected = [("public".to_string(), false), ("mixed".to_string(), true)];
    assert_eq!(other_zones(vcs, &public).await, expected);
    let full = other_zones(vcs, &both).await;
    assert!(full.iter().all(|(_, other)| !other), "{full:?}");

    let retention = NativeHistoryRetention {
        keep_seqs: 1,
        older_than_unix: i64::MAX,
    };
    let pruned = vcs
        .prune_zone_history(REPO, &zone("private"), retention)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pruned.deltas, 1);
    assert_eq!(other_zones(vcs, &public).await, expected);
    let page = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 2, NativeDeltaPageLimit::default())
        .await
        .unwrap();
    let lossy = page
        .sources
        .iter()
        .map(|source| source.has_other_zones)
        .collect::<Vec<_>>();
    assert_eq!(lossy, [true, false]);
}

#[tokio::test]
async fn native_vcs_mixed_changes_stay_redacted_after_a_purge_empties_their_sibling() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    mixed_history(vcs).await;
    let page = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 2, NativeDeltaPageLimit::default())
        .await
        .unwrap();
    assert_eq!(page.sources[0].sibling_zones, [zone("private")]);
    assert!(!page.sources[0].has_other_zones);

    let mut rebuild = commit(
        vec![
            zone_commit("public", 2, vec![upsert("/secret/plan.txt", b"p1")]),
            zone_commit("private", 1, Vec::new()),
        ],
        Vec::new(),
    );
    rebuild.policy_digest = "policy-b".into();
    let purged = BTreeMap::from([(zone("private"), vec![path("/secret/plan.txt")])]);
    vcs.rebuild_zones(rebuild, purged).await.unwrap();
    let public = other_zones(vcs, &[zone("public")]).await;
    let mixed = public.iter().find(|(message, _)| message == "mixed");
    assert_eq!(mixed, Some(&("mixed".to_string(), true)), "{public:?}");
}
