use super::*;
use crate::{
    db::{MetadataStore, NativeVcsStore, migration_tests::migrated_store},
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

mod deletion;
mod fences;
mod large_scale;
mod rebase;
mod rebuild;
mod redaction;
mod web_reads;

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

async fn stage_slab(vcs: &NativeVcsStore, slab: &NativeSlabWrite) {
    vcs.record_pending_slab(&NativePendingSlab {
        repo_id: REPO.into(),
        incarnation_id: INCARNATION.into(),
        zone: slab.zone.clone(),
        slab_id: slab.slab_id.clone(),
        object_key: slab.object_key.clone(),
    })
    .await
    .unwrap();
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
async fn native_vcs_latest_change_and_policy_digest_follow_commit_order() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let first = commit(
        vec![zone_commit("private", 0, vec![upsert("/s.txt", b"s")])],
        vec![inline("private", b"s")],
    );
    vcs.commit(first.clone()).await.unwrap();
    let mut second = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a")])],
        vec![inline("public", b"a")],
    );
    second.occurred_at_unix = 1;
    vcs.commit(second.clone()).await.unwrap();
    let both = [zone("public"), zone("private")];
    assert_eq!(
        vcs.latest_change(REPO, &both).await.unwrap(),
        Some(second.change_id)
    );
    assert_eq!(
        vcs.latest_change(REPO, &[zone("private")]).await.unwrap(),
        Some(first.change_id)
    );

    let mut changed_policy = commit(
        vec![zone_commit("public", 1, vec![upsert("/b.txt", b"b")])],
        vec![inline("public", b"b")],
    );
    changed_policy.policy_digest = "policy-b".into();
    vcs.commit(changed_policy).await.unwrap();
    let heads = vcs.zone_heads(REPO, &both).await.unwrap();
    assert_eq!(heads[&zone("public")].policy_digest, "policy-a");
    assert_eq!(heads[&zone("private")].policy_digest, "policy-a");
    vcs.mark_policy_digest(REPO, &zone("public"), 1, "policy-b")
        .await
        .unwrap();
    assert_eq!(
        vcs.zone_heads(REPO, &both).await.unwrap()[&zone("public")].policy_digest,
        "policy-a"
    );
    vcs.mark_policy_digest(REPO, &zone("public"), 2, "policy-b")
        .await
        .unwrap();
    let heads = vcs.zone_heads(REPO, &both).await.unwrap();
    assert_eq!(heads[&zone("public")].head_seq, 2);
    assert_eq!(heads[&zone("public")].policy_digest, "policy-b");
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

#[tokio::test]
async fn native_vcs_commit_rejects_an_expired_upload_ticket() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let ticket = NativeUploadTicket {
        ticket_id: "ticket-expired".into(),
        repo_id: REPO.into(),
        view: ViewId::parse("public").unwrap(),
        author_id: "owner".into(),
        incarnation_id: INCARNATION.into(),
        policy_digest: "policy-a".into(),
        expected_zone_seqs: BTreeMap::from([(zone("public"), 0)]),
        expires_at_unix: 1_700_000_100,
    };
    vcs.insert_upload_ticket(&ticket, 1_700_000_000)
        .await
        .unwrap();
    let mut attempt = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    attempt.consume_ticket = Some("ticket-expired".into());
    let expired = vcs.commit(attempt).await.unwrap_err();
    assert_eq!(expired.kind, PostgresErrorKind::Conflict);
    assert!(expired.to_string().contains("expired"), "{expired}");
    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")].head_seq,
        0
    );
}

fn delete(raw: &str) -> DeltaOp {
    DeltaOp::Delete { path: path(raw) }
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
async fn native_vcs_rejects_files_below_another_zones_file() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit("private", 0, vec![upsert("/docs", b"p1")])],
        vec![inline("private", b"p1")],
    ))
    .await
    .unwrap();
    assert_overlap_rejected(
        &vcs,
        commit(
            vec![zone_commit(
                "public",
                0,
                vec![upsert("/docs/public.txt", b"d1")],
            )],
            vec![inline("public", b"d1")],
        ),
    )
    .await;
    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")].head_seq,
        0
    );
}

#[tokio::test]
async fn native_vcs_allows_replacing_another_zones_directory_in_one_commit() {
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
    let heads = vcs
        .commit(commit(
            vec![
                zone_commit("private", 1, vec![delete("/docs/private.txt")]),
                zone_commit("public", 0, vec![upsert("/docs", b"d1")]),
            ],
            vec![inline("public", b"d1")],
        ))
        .await
        .unwrap();
    assert_eq!(heads, self::heads(&[("private", 2), ("public", 1)]));
    let states = vcs
        .path_versions_at(REPO, &zone("public"), &[path("/docs")], 1)
        .await
        .unwrap();
    assert!(states[&path("/docs")].entry.is_some());
}

#[tokio::test]
async fn native_vcs_zone_deltas_stop_at_the_advertised_frontier() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    for (head, contents) in [b"v1", b"v2", b"v3"].iter().enumerate() {
        vcs.commit(commit(
            vec![zone_commit(
                "public",
                head as u64,
                vec![upsert("/a.txt", *contents)],
            )],
            vec![inline("public", *contents)],
        ))
        .await
        .unwrap();
    }
    let deltas = vcs
        .zone_deltas_after(REPO, &zone("public"), 0, 2, NativeDeltaPageLimit::default())
        .await
        .unwrap()
        .deltas;
    assert_eq!(
        deltas
            .iter()
            .map(|delta| delta.zone_seq)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let deltas = vcs
        .zone_deltas_after(REPO, &zone("public"), 1, 3, NativeDeltaPageLimit::default())
        .await
        .unwrap()
        .deltas;
    assert_eq!(
        deltas
            .iter()
            .map(|delta| delta.zone_seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

#[tokio::test]
async fn native_vcs_zone_deltas_after_pages_by_delta_op_and_byte_limits() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            0,
            vec![upsert("/a.txt", b"a1"), upsert("/b.txt", b"b1")],
        )],
        vec![inline("public", b"a1"), inline("public", b"b1")],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![upsert("/c.txt", b"c2"), upsert("/d.txt", b"d2")],
        )],
        vec![inline("public", b"c2"), inline("public", b"d2")],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit("public", 2, vec![upsert("/e.txt", b"e3")])],
        vec![inline("public", b"e3")],
    ))
    .await
    .unwrap();

    let by_ops = vcs
        .zone_deltas_after(
            REPO,
            &zone("public"),
            0,
            3,
            NativeDeltaPageLimit {
                max_deltas: 10,
                max_ops: 3,
                max_bytes: usize::MAX,
                allow_first_oversized: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        by_ops
            .deltas
            .iter()
            .map(|delta| delta.zone_seq)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(by_ops.ops, 2);

    let oversized_first = vcs
        .zone_deltas_after(
            REPO,
            &zone("public"),
            0,
            3,
            NativeDeltaPageLimit {
                max_deltas: 10,
                max_ops: 1,
                max_bytes: 1,
                allow_first_oversized: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        oversized_first
            .deltas
            .iter()
            .map(|delta| delta.zone_seq)
            .collect::<Vec<_>>(),
        [1]
    );

    let rejected_oversized = vcs
        .zone_deltas_after(
            REPO,
            &zone("public"),
            0,
            3,
            NativeDeltaPageLimit {
                max_deltas: 10,
                max_ops: 1,
                max_bytes: 1,
                allow_first_oversized: false,
            },
        )
        .await
        .unwrap();
    assert!(rejected_oversized.deltas.is_empty());

    let rest = vcs
        .zone_deltas_after(
            REPO,
            &zone("public"),
            1,
            3,
            NativeDeltaPageLimit {
                max_deltas: 10,
                max_ops: 3,
                max_bytes: usize::MAX,
                allow_first_oversized: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rest.deltas
            .iter()
            .map(|delta| delta.zone_seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(rest.ops, 3);
}
