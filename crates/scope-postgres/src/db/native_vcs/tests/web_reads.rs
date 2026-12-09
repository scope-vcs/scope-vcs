use super::*;
use crate::db::{NativeAuthorFilter, NativeChangeQuery, NativeChangeWindow};

fn current(mut change: NativeCommit) -> NativeCommit {
    change.policy_digest = scope_vcs::policy_digest(&change.repo_config);
    change
}

fn all_private() -> RepoConfig {
    let mut config = repo_config();
    config.files.default = zone("private");
    config.files.rules.clear();
    config
}

#[tokio::test]
async fn native_vcs_public_visibility_follows_the_current_policy_before_any_rebuild() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    assert!(
        !vcs.public_files_visible(REPO, &repo_config())
            .await
            .unwrap()
    );
    vcs.commit(current(commit(
        vec![zone_commit(
            "private",
            0,
            vec![upsert("/secret/key.txt", b"k")],
        )],
        vec![inline("private", b"k")],
    )))
    .await
    .unwrap();
    assert!(
        !vcs.public_files_visible(REPO, &repo_config())
            .await
            .unwrap()
    );
    vcs.commit(current(commit(
        vec![zone_commit("public", 0, vec![upsert("/README.md", b"r")])],
        vec![inline("public", b"r")],
    )))
    .await
    .unwrap();
    assert!(
        vcs.public_files_visible(REPO, &repo_config())
            .await
            .unwrap()
    );
    assert!(
        !vcs.public_files_visible(REPO, &all_private())
            .await
            .unwrap()
    );

    let mut secret_public = repo_config();
    secret_public.files.rules.clear();
    let mut only_secret_public = all_private();
    only_secret_public.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".into(),
        zone: zone("public"),
    }];
    assert!(
        vcs.public_files_visible(REPO, &only_secret_public)
            .await
            .unwrap()
    );
    assert!(
        vcs.public_files_visible(REPO, &secret_public)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn native_vcs_reads_live_paths_and_trees_at_earlier_changes() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let both = [zone("private"), zone("public")];
    vcs.commit(commit(
        vec![
            zone_commit("public", 0, vec![upsert("/a.txt", b"a1")]),
            zone_commit("private", 0, vec![upsert("/secret/s.txt", b"s1")]),
        ],
        vec![inline("public", b"a1"), inline("private", b"s1")],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![upsert("/a.txt", b"a2"), upsert("/b.txt", b"b1")],
        )],
        vec![inline("public", b"a2"), inline("public", b"b1")],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            2,
            vec![DeltaOp::Delete {
                path: path("/b.txt"),
            }],
        )],
        Vec::new(),
    ))
    .await
    .unwrap();

    let live = vcs.live_path(REPO, &both, &path("/a.txt")).await.unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].0, zone("public"));
    assert_eq!(live[0].1.object_id, blob_id(b"a2"));
    assert!(
        vcs.live_path(REPO, &both, &path("/b.txt"))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        vcs.live_path(REPO, &[zone("public")], &path("/secret/s.txt"))
            .await
            .unwrap()
            .is_empty()
    );

    assert_eq!(
        vcs.zone_seqs_at(REPO, &both, 1).await.unwrap(),
        BTreeMap::from([(zone("private"), 1), (zone("public"), 1)])
    );
    assert_eq!(
        vcs.zone_seqs_at(REPO, &both, 2).await.unwrap(),
        BTreeMap::from([(zone("private"), 1), (zone("public"), 2)])
    );
    let vcs = &vcs;
    let entries = |seq| async move {
        vcs.zone_entries_at(REPO, &zone("public"), seq)
            .await
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path.as_str().to_string(), entry.object_id))
            .collect::<Vec<_>>()
    };
    assert_eq!(entries(1).await, [("/a.txt".to_string(), blob_id(b"a1"))]);
    assert_eq!(
        entries(2).await,
        [
            ("/a.txt".to_string(), blob_id(b"a2")),
            ("/b.txt".to_string(), blob_id(b"b1"))
        ]
    );
    assert_eq!(entries(3).await, [("/a.txt".to_string(), blob_id(b"a2"))]);
}

#[tokio::test]
async fn native_vcs_change_queries_filter_authors_and_emptied_changes_in_sql() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let by = |author: &str, contents: &'static [u8], head: u64| {
        let mut change = commit(
            vec![zone_commit(
                "public",
                head,
                vec![upsert("/a.txt", contents)],
            )],
            vec![inline("public", contents)],
        );
        change.author_id = author.into();
        change
    };
    let pushed = by("owner", b"one", 0);
    let rebuilt = by("scope", b"two", 1);
    let emptied = by("owner", b"three", 2);
    let emptied_id = emptied.change_id;
    for change in [pushed.clone(), rebuilt.clone(), emptied] {
        vcs.commit(change).await.unwrap();
    }
    store
        .db
        .execute_unprepared(&format!(
            "UPDATE scope_vcs_delta_log SET ops_json = '[]'::jsonb
             WHERE change_id = '{}'",
            emptied_id.to_hex()
        ))
        .await
        .unwrap();
    let vcs = &vcs;
    let ids = |author| async move {
        vcs.changes(NativeChangeQuery {
            repo_id: REPO,
            zones: &[zone("public")],
            window: NativeChangeWindow::Before(None),
            search: None,
            redacted_message: None,
            author,
            limit: 10,
        })
        .await
        .unwrap()
        .into_iter()
        .map(|change| change.change_id)
        .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(NativeAuthorFilter::All).await,
        [rebuilt.change_id, pushed.change_id]
    );
    assert_eq!(
        ids(NativeAuthorFilter::Only("scope")).await,
        [rebuilt.change_id]
    );
    assert_eq!(
        ids(NativeAuthorFilter::Exclude("scope")).await,
        [pushed.change_id]
    );
}
