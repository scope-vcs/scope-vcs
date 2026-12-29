use super::*;
use crate::db::{
    NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor, NativeReplayLimits,
    native_vcs::anchors::insert_anchors,
};
use sea_orm::TransactionTrait;

const TARGET: NativeAnchorTarget<'_> = NativeAnchorTarget {
    repo_id: REPO,
    incarnation_id: INCARNATION,
    scope: NativeAnchorScope::View("private"),
};

fn recorded(repo_seq: u64) -> NativeGitAnchor {
    NativeGitAnchor {
        zone_seqs: BTreeMap::from([(zone("private"), repo_seq)]),
        repo_seq,
        git_oid: format!("{repo_seq:040x}"),
        commit_object: "tree".into(),
    }
}

#[tokio::test]
async fn recording_commits_holds_off_deletion_without_blocking_a_merge() {
    let store = store_with_repo().await;
    let recording = store.db.begin().await.unwrap();
    insert_anchors(&recording, TARGET, &[recorded(1)])
        .await
        .unwrap();
    let lock = |strength: &str| {
        let query = format!("SELECT id FROM scope_repositories FOR {strength} NOWAIT");
        let db = store.db.clone();
        async move { db.execute_unprepared(&query).await }
    };
    lock("NO KEY UPDATE").await.unwrap();
    assert!(lock("UPDATE").await.is_err());
}

#[tokio::test]
async fn history_is_newest_first_even_when_a_request_base_shares_a_commit() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    let shared = NativeGitAnchor {
        git_oid: recorded(1).git_oid,
        ..recorded(2)
    };
    let versions = [recorded(1), shared.clone(), recorded(3)];
    vcs.record_git_anchors(TARGET, &versions, false)
        .await
        .unwrap();
    let bases = [recorded(1).zone_seqs];
    let query = NativeAnchorQuery {
        bases: &bases,
        window: 2,
        ..NativeAnchorQuery::default()
    };
    let found = vcs.git_anchors(TARGET, query).await.unwrap();
    assert_eq!(found.chain, [recorded(3), shared]);
    assert_eq!(found.exact, [recorded(1)]);
}

#[tokio::test]
async fn a_long_replay_stops_at_too_many_changes_files_or_message_bytes() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    let sizes = [("public", 1, 10), ("public", 3, 500), ("private", 1, 10)];
    let mut heads = BTreeMap::new();
    for (name, files, message) in sizes.into_iter().chain([("public", 1, 10)]) {
        let head = heads.entry(name).or_insert(0);
        let ops = (0..files).map(|file| upsert(&format!("/{name}/{file}"), b"file"));
        let change = commit(vec![zone_commit(name, *head, ops.collect())], Vec::new());
        vcs.commit(named(change, &"m".repeat(message)))
            .await
            .unwrap();
        *head += 1;
    }
    let zones = [zone("private"), zone("public")];
    let any = NativeReplayLimits {
        changes: 100,
        files_per_zone: 100,
        message_bytes: 1000,
    };
    let limited = |changes, files_per_zone, message_bytes| NativeReplayLimits {
        changes,
        files_per_zone,
        message_bytes,
    };
    for (limits, start) in [
        (any, 0),
        (limited(3, 100, 1000), 1),
        (limited(2, 100, 1000), 2),
        (limited(100, 4, 1000), 1),
        (limited(100, 3, 1000), 2),
        (limited(100, 100, 520), 1),
        (limited(100, 100, 519), 2),
    ] {
        let found = vcs.oldest_replayable_seq(REPO, &zones, limits).await;
        assert_eq!(found.unwrap(), start, "{limits:?}");
    }
}
