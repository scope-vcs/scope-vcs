use super::{
    commit::overlap_query,
    object_rows::{commit_ops, missing_object_query},
    *,
};
use crate::{
    db::{
        MetadataStore, NativeAuthorFilter, NativeChangeQuery, NativeChangeWindow,
        NativeHistoryRetention, NativeVcsStore, migration_tests::migrated_store, sql::pg_statement,
    },
    error::PostgresErrorKind,
};
use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ViewId,
    views::ZoneId,
};
use scope_vcs::{ChangeId, CommittedZone, DeltaOp, FileMode, ZoneEntry, ZoneManifest, blob_id};
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use std::collections::BTreeMap;

mod anchors;
mod first_push;
mod github_sync;
mod history;
mod stored_files;

const REPO: &str = "owner/repo";

const INCARNATION: &str = "repoi_native";

fn repo_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".into(),
        zone: zone("private"),
    }]
    .into();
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
        policy_digest: scope_vcs::policy_digest(&repo_config()),
        zones,
        slabs: Vec::new(),
        objects,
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
    let snapshot = vcs
        .checkout_snapshot(
            REPO,
            INCARNATION,
            &scope_vcs::policy_digest(&repo_config()),
            &[zone("public"), zone("private")],
        )
        .await
        .unwrap();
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

    let public = zone("public");
    let first = snapshot.frontiers().await.unwrap();
    let indexes = snapshot.zone_manifest_indexes().await.unwrap();
    let chunks = snapshot
        .zone_manifest_chunks(&public, &[indexes[&public].chunks[0].key.clone()])
        .await
        .unwrap();
    let page = snapshot
        .deltas_after(&public, 0, NativeDeltaPageLimit::default())
        .await
        .unwrap();
    assert_eq!(page.deltas.len(), 1);
    assert_eq!(snapshot.change_id, Some(page.deltas[0].change_id));
    assert_eq!(first[&public].head_seq, 1);
    assert_eq!(indexes[&public].head_seq, 1);
    assert_eq!(chunks.values().next(), first[&public].manifest.as_ref());
    snapshot.finish().await.unwrap();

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
}

#[tokio::test]
async fn native_vcs_zone_entries_at_an_older_update_keep_byte_order_and_latest_versions() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let delete = |raw| DeltaOp::Delete { path: path(raw) };
    let updates = [
        vec![
            upsert("/a.txt", b"a1"),
            upsert("/a/b.txt", b"b1"),
            upsert("/a-b.txt", b"c1"),
            upsert("/ab.txt", b"d1"),
            upsert("/B.txt", b"e1"),
            upsert("/Z.txt", b"f1"),
        ],
        vec![
            upsert("/a.txt", b"a2"),
            delete("/a-b.txt"),
            delete("/ab.txt"),
        ],
        vec![upsert("/a-b.txt", b"c3")],
        vec![upsert("/a.txt", b"a4"), delete("/Z.txt")],
    ];
    for (head, ops) in (0..).zip(updates) {
        vcs.commit(commit(vec![zone_commit("public", head, ops)], Vec::new()))
            .await
            .unwrap();
    }

    let entries = vcs.zone_entries_at(REPO, &zone("public"), 3).await.unwrap();
    let expected = [
        ("/B.txt", b"e1"),
        ("/Z.txt", b"f1"),
        ("/a-b.txt", b"c3"),
        ("/a.txt", b"a2"),
        ("/a/b.txt", b"b1"),
    ]
    .map(|(raw, contents)| ZoneEntry {
        path: path(raw),
        mode: FileMode::Regular,
        object_id: blob_id(contents),
        size_bytes: 2,
    });
    assert_eq!(entries, expected);
}

#[tokio::test]
async fn native_vcs_public_visibility_follows_live_public_files_and_the_current_policy() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let mut opened = repo_config();
    opened.files.rules.clear();
    let steps = [
        (
            vec![
                zone_commit("private", 0, vec![upsert("/secret/a.txt", b"a")]),
                zone_commit("public", 0, vec![upsert("/.scope/RULES.md", b"rules")]),
            ],
            false,
        ),
        (
            vec![zone_commit("public", 1, vec![upsert("/.scopes/a", b"b")])],
            true,
        ),
        (
            vec![zone_commit(
                "public",
                2,
                vec![DeltaOp::Delete {
                    path: path("/.scopes/a"),
                }],
            )],
            false,
        ),
    ];
    for (step, (zones, visible)) in steps.into_iter().enumerate() {
        vcs.commit(commit(zones, Vec::new())).await.unwrap();
        for (config, expected) in [(repo_config(), visible), (opened.clone(), true)] {
            let answer = vcs.public_files_visible(REPO, &config).await.unwrap();
            assert_eq!(answer, expected, "step {step}");
        }
    }
}

#[tokio::test]
async fn native_vcs_public_visibility_check_skips_the_files_of_other_repositories() {
    let store = store_with_repo().await;
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_repositories (
                id, owner_handle, name, owner_user_id, publication_state, change_version,
                content_version, repo_config, policy, incarnation_id, vcs_backend
             ) SELECT 'owner/other', owner_handle, 'other', owner_user_id, publication_state,
                change_version, content_version, repo_config, policy, 'repoi_other', vcs_backend
               FROM scope_repositories;
             INSERT INTO scope_vcs_path_versions
                (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
             SELECT 'owner/other', 'private', '/f' || n, 1, 0, repeat('0', 64), 1, FALSE, TRUE
             FROM generate_series(1, 10000) n;
             ANALYZE scope_vcs_path_versions;",
        )
        .await
        .unwrap();
    let tx = store.db.begin().await.unwrap();
    tx.execute_unprepared(&format!(
        "SET LOCAL plan_cache_mode = force_generic_plan;
         PREPARE visible (text, text, text[]) AS SELECT {}",
        files_probe_columns("TRUE", "$1", "$2", "$3")
    ))
    .await
    .unwrap();
    let explained = tx
        .query_one_raw(pg_statement(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)
             EXECUTE visible ('owner/repo', 'digest', '{public}')",
            [],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index::<serde_json::Value>(0)
        .unwrap();
    let plan = &explained[0]["Plan"];
    let pages = ["Shared Hit Blocks", "Shared Read Blocks"]
        .map(|kind| plan[kind].as_u64().unwrap())
        .iter()
        .sum::<u64>();
    assert!(pages < 20, "read {pages} pages: {explained}");
}

#[tokio::test]
async fn agent_instruction_commit_rechecks_the_writer_before_publishing() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let mut change = commit(
        vec![zone_commit(
            "public",
            0,
            vec![upsert("/AGENTS.md", b"rules")],
        )],
        vec![inline("public", b"rules")],
    );
    change.author_id = "removed-member".into();
    let error = vcs.commit_push(change, None, None).await.err().unwrap();
    assert_eq!(error.kind, PostgresErrorKind::PermissionDenied);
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
    let rebased = vcs
        .commit(commit(
            vec![
                zone_commit("public", 0, vec![upsert("/b.txt", b"b1")]),
                zone_commit("private", 0, vec![upsert("/secret/b.txt", b"s1")]),
            ],
            Vec::new(),
        ))
        .await
        .unwrap();
    assert_eq!(rebased, heads(&[("public", 2), ("private", 1)]));
    let paths = vcs
        .path_versions_at(REPO, &zone("public"), &[path("/a.txt"), path("/b.txt")], 2)
        .await
        .unwrap();
    assert_eq!(
        paths[&path("/a.txt")].entry.as_ref().unwrap().object_id,
        blob_id(b"a1")
    );
    assert_eq!(
        paths[&path("/b.txt")].entry.as_ref().unwrap().object_id,
        blob_id(b"b1")
    );
    let push = |expected_head, raw| {
        let ops = vec![upsert(raw, b"c1")];
        vcs.commit(commit(
            vec![zone_commit("public", expected_head, ops)],
            Vec::new(),
        ))
    };
    push(2, "/dir/c.txt").await.unwrap();
    for moved in ["/dir", "/dir/c.txt", "/dir/c.txt/inner.txt"] {
        let error = push(2, moved).await.unwrap_err();
        assert_eq!(error.kind, PostgresErrorKind::Conflict, "{moved}: {error}");
    }
    push(2, "/dir-beside").await.unwrap();
}

#[tokio::test]
async fn native_vcs_upload_tickets_serialize_retries_and_expire_receipts() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let ticket = NativeUploadTicket {
        ticket_id: "ticket-1".into(),
        repo_id: REPO.into(),
        view: ViewId::parse("public").unwrap(),
        author_id: "owner".into(),
        incarnation_id: INCARNATION.into(),
        policy_digest: scope_vcs::policy_digest(&repo_config()),
        expected_zone_seqs: BTreeMap::from([(zone("public"), 0)]),
        expires_at_unix: 2_000_000_000,
    };
    vcs.insert_upload_ticket(&ticket, 1_700_000_000)
        .await
        .unwrap();
    let first = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    let mut second = first.clone();
    second.change_id = ChangeId::random().unwrap();
    let attempt = || NativePushAttempt {
        ticket_id: &ticket.ticket_id,
        view: &ticket.view,
        request_digest: "original".into(),
    };
    let (left, right) = tokio::join!(
        vcs.commit_push(first, Some(attempt()), None),
        vcs.commit_push(second, Some(attempt()), None),
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    assert_ne!(left.replayed, right.replayed);
    assert_eq!(left.response, right.response);
    assert_eq!(
        left.response.frontier,
        BTreeMap::from([(zone("public"), 1)])
    );
    assert_eq!(vcs.upload_ticket("ticket-1").await.unwrap(), None);
    assert_eq!(vcs.repository_change_version(REPO).await.unwrap(), Some(2));
    let original = attempt();
    let receipt = |incarnation| {
        vcs.push_receipt(&original, REPO, incarnation, "owner", &ticket.policy_digest)
    };
    assert_eq!(receipt(INCARNATION).await.unwrap(), Some(left.response));
    assert_eq!(receipt("recreated").await.unwrap(), None);
    let other_view = ViewId::parse("private").unwrap();
    let wrong_view = NativePushAttempt {
        view: &other_view,
        ..attempt()
    };
    assert_eq!(
        vcs.push_receipt(
            &wrong_view,
            REPO,
            INCARNATION,
            "owner",
            &ticket.policy_digest
        )
        .await
        .unwrap(),
        None
    );
    store
        .db
        .execute_unprepared("UPDATE scope_vcs_push_receipts SET retry_until_unix = 0")
        .await
        .unwrap();
    assert_eq!(receipt(INCARNATION).await.unwrap(), None);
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

#[tokio::test]
async fn native_vcs_accepts_neighbours_of_a_stored_path_and_reuses_deleted_ones() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let stored = ["/docs/a.txt", "/notes", "/old", "/old-dir/a.txt"];
    let stored = stored.map(|raw| upsert(raw, b"stored")).to_vec();
    vcs.commit(commit(vec![zone_commit("private", 0, stored)], Vec::new()))
        .await
        .unwrap();
    let sorted_beside_slash = [
        "/doc",
        "/docs-",
        "/docs.txt",
        "/docs0",
        "/notes-/a",
        "/notes0/a",
    ];
    let neighbours = sorted_beside_slash.map(|raw| upsert(raw, b"near")).to_vec();
    vcs.commit(commit(
        vec![zone_commit("public", 0, neighbours)],
        Vec::new(),
    ))
    .await
    .unwrap();
    for inside in ["/notes/a.txt", "/notes/deep/er/a.txt"] {
        assert_overlap_rejected(
            &vcs,
            commit(
                vec![zone_commit("public", 1, vec![upsert(inside, b"in")])],
                Vec::new(),
            ),
        )
        .await;
    }
    let deleted = ["/old", "/old-dir/a.txt"].map(|raw| DeltaOp::Delete { path: path(raw) });
    vcs.commit(commit(
        vec![
            zone_commit("private", 1, deleted.to_vec()),
            zone_commit(
                "public",
                1,
                vec![upsert("/old/a.txt", b"new"), upsert("/old-dir", b"new")],
            ),
        ],
        Vec::new(),
    ))
    .await
    .unwrap();
}

fn rows_read(plan: &serde_json::Value) -> f64 {
    let own = [
        "Actual Rows",
        "Rows Removed by Filter",
        "Rows Removed by Join Filter",
    ]
    .iter()
    .filter_map(|key| plan[*key].as_f64())
    .sum::<f64>()
        * plan["Actual Loops"].as_f64().unwrap_or_default();
    let children = plan["Plans"].as_array().into_iter().flatten();
    own + children.map(rows_read).sum::<f64>()
}

async fn analyze_only_another_repository(db: &DatabaseConnection) {
    db.execute_unprepared(
        "INSERT INTO scope_repositories (
                id, owner_handle, name, owner_user_id, publication_state, change_version,
                content_version, repo_config, policy, incarnation_id, vcs_backend
             ) SELECT 'owner/other', owner_handle, 'other', owner_user_id, publication_state,
                change_version, content_version, repo_config, policy, 'repoi_other', vcs_backend
               FROM scope_repositories;
             INSERT INTO scope_vcs_path_versions
                (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
             SELECT 'owner/other', 'public', '/f' || n, 1, 0, repeat('0', 64), 1, FALSE, TRUE
             FROM generate_series(1, 10000) n;
             INSERT INTO scope_vcs_objects
                (repo_id, zone_id, object_id, storage_kind, inline_bytes, size_bytes)
             SELECT 'owner/other', 'public', lpad(n::text, 64, '0'), 'inline', '', 0
             FROM generate_series(1, 10000) n;
             ANALYZE scope_vcs_path_versions, scope_vcs_objects;",
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn native_vcs_push_checks_probe_once_per_file_when_statistics_miss_the_repository() {
    const FILES: usize = 1_000;
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    analyze_only_another_repository(&store.db).await;
    let first_push = commit(
        vec![zone_commit(
            "public",
            0,
            (0..FILES)
                .map(|n| {
                    let path = format!("/src/d{}/f{n}.rs", n % 20);
                    upsert(&path, path.as_bytes())
                })
                .collect(),
        )],
        Vec::new(),
    );
    vcs.commit(first_push.clone()).await.unwrap();
    for check in [
        overlap_query(&first_push),
        missing_object_query(REPO, commit_ops(&first_push)),
    ] {
        let mut check = check.unwrap();
        check.sql = format!("EXPLAIN (ANALYZE, FORMAT JSON) {}", check.sql);
        let explained = store.db.query_one_raw(check).await.unwrap().unwrap();
        let explained = explained.try_get_by_index::<serde_json::Value>(0).unwrap();
        let rows = rows_read(&explained[0]["Plan"]);
        assert!(rows > FILES as f64, "{explained}");
        assert!(rows < (FILES * 20) as f64, "read {rows} rows: {explained}");
    }
}

async fn other_zones(vcs: &NativeVcsStore, zones: &[ZoneId]) -> Vec<(String, bool)> {
    vcs.restricted_view_summaries(NativeChangeQuery {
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
    vcs.rebuild_zones(rebuild, purged, None).await.unwrap();
    let public = other_zones(vcs, &[zone("public")]).await;
    let mixed = public.iter().find(|(message, _)| message == "mixed");
    assert_eq!(mixed, Some(&("mixed".to_string(), true)), "{public:?}");
}

#[tokio::test]
async fn competing_decline_leaves_the_repository_row_free_for_approval() {
    use crate::db::{
        VisibilityDecision,
        locks::{RepositoryLock, backend_pid, lock_repository, wait_for_transaction_waiter},
    };
    use scope_domain::repository::RepositoryIncarnation;

    let store = store_with_repo().await;
    store.db.execute_unprepared(
        "INSERT INTO scope_visibility_requests (id, incarnation_id, base_version, created_at_unix, proposal)
         VALUES ('vis_race', 'repoi_native', 1, 1, '{}')"
    ).await.unwrap();
    let approval = store.db.begin().await.unwrap();
    lock_repository(&approval, REPO, RepositoryLock::MainWrite)
        .await
        .unwrap();
    approval.execute_unprepared(
        "UPDATE scope_visibility_requests SET approved = true, decided_at_unix = 2 WHERE id = 'vis_race'"
    ).await.unwrap();
    let repo = RepositoryIncarnation::new(REPO, INCARNATION).unwrap();
    let decision = VisibilityDecision {
        repo: &repo,
        request_id: "vis_race",
        reviewer_id: "owner",
        now: 2,
    };
    let pid = backend_pid(&approval).await;
    let finish = async {
        wait_for_transaction_waiter(&store, pid).await;
        approval.execute_unprepared("SELECT id FROM scope_repositories WHERE id = 'owner/repo' FOR NO KEY UPDATE NOWAIT").await.unwrap();
        approval.commit().await.unwrap();
    };
    let repositories = store.repositories();
    let (declined, ()) = tokio::join!(repositories.decline_visibility(&decision), finish);
    assert_eq!(declined.unwrap_err().kind, PostgresErrorKind::Conflict);
}

#[tokio::test]
async fn visibility_policy_change_leaves_the_repository_row_free_for_a_push() {
    use crate::db::locks::{backend_pid, wait_for_transaction_waiter};
    use scope_domain::repository::RepositoryIncarnation;

    let store = store_with_repo().await;
    let repo = RepositoryIncarnation::new(REPO, INCARNATION).unwrap();
    let push = store.db.begin().await.unwrap();
    commit::lock_repository(&push, REPO).await.unwrap();
    commit::fence_repository(&push, REPO, INCARNATION, None)
        .await
        .unwrap();
    let pid = backend_pid(&push).await;
    let finish = async {
        wait_for_transaction_waiter(&store, pid).await;
        push.execute_unprepared(
            "SELECT id FROM scope_repositories WHERE id = 'owner/repo' FOR NO KEY UPDATE NOWAIT",
        )
        .await
        .unwrap();
        push.commit().await.unwrap();
    };
    let repositories = store.repositories();
    let (updated, ()) = tokio::join!(
        repositories.set_visibility_review(&repo, "owner", true),
        finish
    );
    updated.unwrap();
}

#[tokio::test]
async fn saving_request_commits_gives_up_instead_of_queueing_behind_a_push() {
    use sea_orm::TransactionTrait;

    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let push = store.db.begin().await.unwrap();
    commit::lock_repository(&push, REPO).await.unwrap();
    let digest = scope_vcs::policy_digest(&repo_config());
    let scope = NativeRequestTipScope {
        repo_id: REPO,
        incarnation_id: INCARNATION,
        view_id: "private",
        policy_digest: &digest,
    };
    let saved = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        vcs.record_request_git_tips(scope, Vec::new()),
    )
    .await
    .expect("a save must not wait for the push to finish");
    let error = saved.unwrap_err().to_string();
    assert!(error.contains("lock timeout"), "{error}");
    push.commit().await.unwrap();
    vcs.record_request_git_tips(scope, Vec::new())
        .await
        .unwrap();
}
