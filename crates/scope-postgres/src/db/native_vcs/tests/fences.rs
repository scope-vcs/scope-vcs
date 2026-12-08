use super::*;

#[tokio::test]
async fn native_vcs_commits_reject_a_stale_incarnation_or_policy_without_writing() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let mut recreated = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    recreated.incarnation_id = "repoi_previous".into();
    let error = vcs.commit(recreated).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::NotFound, "{error}");

    let mut stale_policy = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    stale_policy.repo_config.files.rules.clear();
    let error = vcs.commit(stale_policy).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::Conflict, "{error}");
    assert!(error.to_string().contains("policy changed"), "{error}");

    let mut stale_default = commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    );
    stale_default.repo_config.files.default = zone("private");
    let error = vcs.commit(stale_default).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::Conflict, "{error}");

    assert_eq!(
        vcs.zone_frontiers(REPO, &[zone("public")]).await.unwrap()[&zone("public")].head_seq,
        0
    );
    assert!(
        vcs.published_objects_in(REPO, &[zone("public")], &[blob_id(b"a1")], None)
            .await
            .unwrap()
            .is_empty()
    );

    vcs.commit(commit(
        vec![zone_commit("public", 0, vec![upsert("/a.txt", b"a1")])],
        vec![inline("public", b"a1")],
    ))
    .await
    .unwrap();
    let slab = NativeSlabWrite {
        zone: zone("public"),
        slab_id: "compacted".into(),
        object_key: "vcs/compacted".into(),
        key_version: 1,
        compressed_bytes: 8,
    };
    let error = vcs
        .move_inline_objects_to_slab(REPO, "repoi_previous", &slab, &[blob_id(b"a1")])
        .await
        .unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::NotFound, "{error}");
    assert!(
        vcs.slab(REPO, INCARNATION, &zone("public"), "compacted")
            .await
            .unwrap()
            .is_none()
    );
}

fn rules(exact_own: &[&str], recursive_own: &[&str], foreign: &[&str]) -> NativePolicyRules {
    let owned = |rules: &[&str]| rules.iter().map(|rule| (*rule).to_string()).collect();
    NativePolicyRules {
        exact_own: owned(exact_own),
        recursive_own: owned(recursive_own),
        foreign: owned(foreign),
    }
}

#[tokio::test]
async fn native_vcs_policy_candidates_include_history_and_keep_exact_rules_exact() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            0,
            vec![
                upsert("/docs", b"d"),
                upsert("/gone.txt", b"g"),
                upsert("/notes/a.md", b"n"),
            ],
        )],
        vec![
            inline("public", b"d"),
            inline("public", b"g"),
            inline("public", b"n"),
        ],
    ))
    .await
    .unwrap();
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            1,
            vec![
                delete("/gone.txt"),
                delete("/docs"),
                upsert("/docs/secret.txt", b"s"),
            ],
        )],
        vec![inline("public", b"s")],
    ))
    .await
    .unwrap();
    let candidates = |rules: NativePolicyRules, unmatched: bool| {
        let vcs = vcs.clone();
        async move {
            vcs.zone_policy_candidates(REPO, &zone("public"), &rules, unmatched)
                .await
                .unwrap()
                .into_iter()
                .map(|path| path.as_str().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        candidates(rules(&["/docs"], &["/notes"], &[]), true).await,
        ["/docs/secret.txt", "/gone.txt"]
    );
    assert_eq!(
        candidates(rules(&[], &["/docs", "/notes"], &[]), true).await,
        ["/gone.txt"]
    );
    assert_eq!(
        candidates(rules(&[], &[], &["/GONE.txt"]), false).await,
        ["/gone.txt"]
    );
    assert!(candidates(rules(&[], &[], &[]), false).await.is_empty());
}

#[tokio::test]
async fn native_vcs_live_file_probe_ignores_deleted_and_control_paths() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let public = [zone("public")];
    assert!(!vcs.has_live_files(REPO, &public).await.unwrap());
    vcs.commit(commit(
        vec![zone_commit(
            "public",
            0,
            vec![upsert("/.scope/rules.json", b"r"), upsert("/a.txt", b"a")],
        )],
        vec![inline("public", b"r"), inline("public", b"a")],
    ))
    .await
    .unwrap();
    assert!(vcs.has_live_files(REPO, &public).await.unwrap());
    assert!(!vcs.has_live_files(REPO, &[zone("private")]).await.unwrap());
    vcs.commit(commit(
        vec![zone_commit("public", 1, vec![delete("/a.txt")])],
        Vec::new(),
    ))
    .await
    .unwrap();
    assert!(!vcs.has_live_files(REPO, &public).await.unwrap());
}
