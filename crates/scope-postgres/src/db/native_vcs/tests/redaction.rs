use super::*;
use crate::db::{
    NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget, NativeAuthorFilter,
    NativeChangeQuery, NativeChangeWindow, NativeGitAnchor, NativeHistoryRetention,
};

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

fn anchor(repo_seq: u64, oid: char, parent: Option<char>) -> NativeGitAnchor {
    let oid = oid.to_string().repeat(40);
    let parent = parent.map_or(String::new(), |parent| {
        format!("parent {}\n", parent.to_string().repeat(40))
    });
    NativeGitAnchor {
        zone_seqs: BTreeMap::from([(zone("public"), repo_seq)]),
        repo_seq,
        commit_object: format!("tree {}\n{parent}\nmessage\n", "e".repeat(40)),
        git_oid: oid,
    }
}

#[tokio::test]
async fn native_vcs_git_anchors_dedupe_detect_divergence_and_reach_client_haves() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    let target = NativeAnchorTarget {
        repo_id: REPO,
        incarnation_id: INCARNATION,
        scope: NativeAnchorScope::View("public"),
    };
    let first = [anchor(1, 'a', None), anchor(2, 'b', Some('a'))];
    let noop = NativeGitAnchor {
        zone_seqs: BTreeMap::from([(zone("public"), 3)]),
        repo_seq: 3,
        ..anchor(2, 'b', Some('a'))
    };
    let recorded = [first[0].clone(), first[1].clone(), noop];
    assert!(
        !vcs.record_git_anchors(target, &recorded, false)
            .await
            .unwrap()
    );
    let chain = |found: crate::db::NativeGitAnchors| {
        found
            .chain
            .into_iter()
            .map(|anchor| anchor.repo_seq)
            .collect::<Vec<_>>()
    };
    let wide = NativeAnchorQuery {
        window: 10,
        cap: 10,
        ..NativeAnchorQuery::default()
    };
    assert_eq!(chain(vcs.git_anchors(target, wide).await.unwrap()), [2, 1]);

    let forked = [anchor(2, 'f', Some('a'))];
    assert!(
        vcs.record_git_anchors(target, &forked, false)
            .await
            .unwrap()
    );
    let later = [
        anchor(3, 'c', Some('b')),
        anchor(4, 'd', Some('c')),
        anchor(5, 'g', Some('d')),
    ];
    assert!(!vcs.record_git_anchors(target, &later, false).await.unwrap());
    let latest = vcs.git_anchors(target, NativeAnchorQuery::default());
    assert_eq!(chain(latest.await.unwrap()), [5]);
    let haves = ["b".repeat(40)];
    let reaching = NativeAnchorQuery {
        haves: &haves,
        cap: 10,
        ..NativeAnchorQuery::default()
    };
    assert_eq!(
        chain(vcs.git_anchors(target, reaching).await.unwrap()),
        [5, 4, 3, 2]
    );

    let rerooted = [anchor(5, 'h', None)];
    assert!(
        !vcs.record_git_anchors(target, &rerooted, true)
            .await
            .unwrap()
    );
    let all = vcs.git_anchors(target, wide).await.unwrap();
    assert_eq!(chain(all), [5]);
}
