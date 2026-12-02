use super::*;
use crate::git::request_refs::{
    PoolInstall, PoolRepos, ensure_local_bare_repo, install_missing_request_packs,
    packs_to_catch_up,
};
use crate::git_compaction::CompactionOutcome;
use crate::workflow_tests::main_pool::compact_until_idle;

async fn start_stacked_request(state: &AppState, name: &str, base: serde_json::Value) -> String {
    let started = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests"),
        Some(&bearer_header()),
        Some(&serde_json::json!({ "name": name, "view": "private", "base": base }).to_string()),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    response_json(started).await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn pool_packs(
    state: &AppState,
    request_id: &str,
) -> Vec<scope_postgres::db::PooledRequestPack> {
    state
        .metadata
        .repositories()
        .request_pool_packs(TEST_REPO_ID, request_id)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_request_compacts_into_one_pack_that_still_serves_revisions_and_stacked_children() {
    let (state, main_source, _) =
        super::super::super::push_intent_completion::published_git_fixture("request-compaction")
            .await;
    let parent_id = start_request(&state, "compacted").await;
    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    let source = clone_test_repo(&main_source, "request-compaction-checkout", false);
    configure_bearer_header(&source, &remote, &bearer_header());
    run_git(
        Some(&source),
        &["checkout", "-b", "compacted"],
        "create request branch",
    )
    .unwrap();
    let push = |revision: usize| {
        push_change(
            &source,
            &remote,
            "refs/heads/compacted",
            "compacted.txt",
            &format!("revision {revision}\n"),
            &format!("revision {revision}"),
        )
        .unwrap();
        git_head_oid(&source)
    };
    let mut heads = (0..5).map(push).collect::<Vec<_>>();
    let submitted = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{parent_id}/submit"),
        Some(&bearer_header()),
        Some("{}"),
    )
    .await;
    assert_eq!(submitted.status(), StatusCode::OK);
    let pinned_revision = state
        .metadata
        .requests()
        .latest_request_revision(&parent_id)
        .await
        .unwrap()
        .unwrap();
    let pin = heads[4].clone();
    let child_id = start_stacked_request(
        &state,
        "stacked-child",
        serde_json::json!({
            "kind": "request", "request_id": parent_id,
            "revision_id": pinned_revision.id, "head_oid": pin,
        }),
    )
    .await;
    run_git(
        Some(&source),
        &["checkout", "-b", "stacked-child"],
        "create stacked child branch",
    )
    .unwrap();
    commit_file(&source, "child.txt", "stacked on revision 4\n");
    run_git(
        Some(&source),
        &[
            "push",
            &format!("--force-with-lease=refs/heads/stacked-child:{pin}"),
            &remote,
            "HEAD:refs/heads/stacked-child",
        ],
        "push stacked child",
    )
    .unwrap();
    let child_head = git_head_oid(&source);
    run_git(
        Some(&source),
        &["checkout", "compacted"],
        "return to parent",
    )
    .unwrap();
    heads.extend((5..12).map(push));
    assert_eq!(pool_packs(&state, &parent_id).await.len(), 12);
    let child_packs = pool_packs(&state, &child_id).await;
    assert_eq!(child_packs.len(), 1);
    assert!(child_packs[0].prerequisites.contains(&pin));

    let outcomes = compact_until_idle(&state).await;

    assert!(
        outcomes.contains(&CompactionOutcome::Applied),
        "{outcomes:?}"
    );
    assert_eq!(outcomes.last(), Some(&CompactionOutcome::Drained));
    let [compacted] = pool_packs(&state, &parent_id).await.try_into().unwrap();
    assert_eq!(compacted.head_oid, heads[11]);
    assert_eq!(
        compacted.provided_heads().cloned().collect::<BTreeSet<_>>(),
        heads.iter().cloned().collect::<BTreeSet<_>>()
    );
    assert!(
        compacted
            .prerequisites
            .iter()
            .all(|oid| !heads.contains(oid))
    );
    assert_eq!(pool_packs(&state, &child_id).await, child_packs);
    assert!(compact_until_idle(&state).await.is_empty());

    let cold = state.replica_for_tests();
    let incarnation = test_repo_incarnation();
    let repo = find_repo(&cold, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    drop(
        cold.repository_engine
            .materialize_repository(&cold, &incarnation, repo.git_head.as_ref().unwrap())
            .await
            .unwrap(),
    );
    let repos = object_repos(&cold, &test_owner_id()).await;
    let directory = tempfile::tempdir().unwrap();
    let reader = ensure_local_bare_repo(directory.path().join("reader.git")).unwrap();
    repos.add_alternates_to(&reader).unwrap();
    let owner = test_owner_id();
    let install = PoolInstall {
        incarnation: &incarnation,
        config: &repo.repo_config,
        repos: PoolRepos::Full(&repos, &owner, &reader),
    };
    let lineage = cold
        .metadata
        .repositories()
        .git_pool_request_lineage(TEST_REPO_ID, std::slice::from_ref(&child_id))
        .await
        .unwrap()
        .into_iter()
        .map(|request| (request.id.clone(), request))
        .collect();
    let walked = packs_to_catch_up(&cold, &install, &lineage, std::slice::from_ref(&child_head))
        .await
        .unwrap()
        .into_iter()
        .map(|(_, pack)| pack.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        walked,
        BTreeSet::from([child_packs[0].id.clone(), compacted.id.clone()])
    );
    let child = stored_request(&cold, &child_id).await;
    let (installed, _leases) = install_missing_request_packs(
        &cold,
        &install,
        std::slice::from_ref(&child),
        std::slice::from_ref(&child_head),
    )
    .await
    .unwrap();
    assert_eq!(installed, 2);
    for head in [&child_head, &pin, &heads[0]] {
        assert!(has_commit(&reader, head));
    }
    run_git(
        Some(&reader),
        &["rev-list", "--objects", &child_head],
        "read the stacked child from its own pool walk",
    )
    .unwrap();

    let child_staging = prepare_owner_push(&cold, "refs/heads/stacked-child").await;
    for head in [&child_head, &pin] {
        assert!(has_commit(&child_staging, head));
    }
    run_git(
        Some(&child_staging),
        &["rev-list", "--objects", &child_head],
        "read the stacked child after its parent compacted",
    )
    .unwrap();
    fs::remove_dir_all(child_staging).unwrap();

    let request = stored_request(&cold, &parent_id).await;
    let revision = cold
        .metadata
        .requests()
        .latest_request_revision(&parent_id)
        .await
        .unwrap()
        .unwrap();
    let first_revision = heads[0].clone();
    crate::git::request_refs::with_request_revision_store_repo(
        &cold,
        &test_repo_incarnation(),
        &request,
        &revision,
        move |job, revision| {
            run_git(
                Some(job),
                &["diff", &revision.old_head_oid, &revision.new_head_oid],
                "diff the latest compacted revision",
            )?;
            run_git(
                Some(job),
                &["diff", &first_revision, &revision.new_head_oid],
                "diff across every compacted revision",
            )
        },
    )
    .await
    .unwrap();
}
