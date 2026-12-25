use super::*;
use crate::db::{
    NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor, native_vcs::anchors::insert_anchors,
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
