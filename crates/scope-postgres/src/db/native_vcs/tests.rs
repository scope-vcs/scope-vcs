use super::*;
use crate::{
    db::{MetadataStore, migration_tests::migrated_store},
    error::PostgresErrorKind,
};
use scope_domain::{policy::ScopePath, views::ViewId, views::ZoneId};
use scope_vcs::{ChangeId, DeltaOp, FileMode, ObjectId, ZoneManifest, chunking::blob_id};
use sea_orm::ConnectionTrait;
use std::collections::BTreeMap;

const REPO: &str = "owner/repo";

async fn store_with_repo() -> MetadataStore {
    let store = migrated_store();
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('owner', 'owner', 'owner@example.test', TRUE);
             INSERT INTO scope_repositories (
                id, owner_handle, name, owner_user_id, publication_state, change_version,
                content_version, repo_config, policy, incarnation_id
             ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
                'repoi_native');",
        )
        .await
        .unwrap();
    store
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

fn commit(zones: Vec<NativeZoneCommit>, objects: Vec<NativeObjectWrite>) -> NativeCommit {
    NativeCommit {
        repo_id: REPO.into(),
        change_id: ChangeId::random().unwrap(),
        parent_change_id: None,
        author_id: "owner".into(),
        message: "change".into(),
        occurred_at_unix: 1_700_000_000,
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
    assert_eq!(
        heads,
        BTreeMap::from([(zone("private"), 1), (zone("public"), 1)])
    );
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
        .zone_deltas_after(REPO, &zone("public"), 1)
        .await
        .unwrap();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].zone_seq, 2);
    assert_eq!(deltas[0].ops.len(), 2);

    let states = vcs
        .path_states(
            REPO,
            &zone("public"),
            &[path("/a.txt"), path("/b.txt"), path("/c")],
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
        .path_version_at(REPO, &zone("public"), &path("/a.txt"), 1)
        .await
        .unwrap();
    assert_eq!(before.unwrap().object_id, blob_id(b"a1"));
    assert_eq!(
        vcs.path_version_at(REPO, &zone("public"), &path("/a.txt"), 2)
            .await
            .unwrap(),
        None
    );

    let present = vcs
        .published_objects_in(REPO, &[zone("public")], &[blob_id(b"a1"), blob_id(b"s1")])
        .await
        .unwrap();
    assert_eq!(present.len(), 1);
    assert!(present.contains(&(zone("public"), blob_id(b"a1"))));
    let objects = vcs
        .published_objects(REPO, &zone("private"), &[blob_id(b"s1")])
        .await
        .unwrap();
    assert_eq!(
        objects[0].location,
        NativeObjectLocation::Inline(b"s1".to_vec())
    );
    assert!(
        vcs.latest_change(REPO, &[zone("private")])
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn native_vcs_rejects_stale_heads_and_keeps_drafts_unpublished() {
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

    vcs.store_draft_objects(REPO, &[], &[inline("public", b"draft")], None)
        .await
        .unwrap();
    assert!(
        vcs.published_objects_in(REPO, &[zone("public")], &[blob_id(b"draft")])
            .await
            .unwrap()
            .is_empty()
    );
    vcs.store_draft_objects(REPO, &[], &[inline("public", b"a1")], None)
        .await
        .unwrap();
    assert_eq!(
        vcs.published_objects_in(REPO, &[zone("public")], &[blob_id(b"a1")])
            .await
            .unwrap()
            .len(),
        1
    );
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
        base_change_id: None,
        expected_zone_seqs: BTreeMap::from([(zone("public"), 0)]),
        missing_objects: vec![ObjectId::from_bytes([1; 32])],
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
