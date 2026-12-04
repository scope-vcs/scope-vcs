use super::push_intent_completion::published_git_fixture;
use super::*;
use crate::git_compaction::{CompactionOutcome, compact_one_git_repository};
use crate::runtime_budgets::{RuntimeBudgetConfig, RuntimeBudgets};
use scope_domain::repository::git::{GitHead, GitPoolPackStorage};

pub(super) async fn main_pool_packs(
    state: &AppState,
) -> Vec<scope_postgres::db::ListedMainPoolPack> {
    state
        .metadata
        .repositories()
        .main_pool_packs(TEST_REPO_ID)
        .await
        .unwrap()
}

pub(super) async fn assert_pool_pack_discarded(
    state: &AppState,
    pack: &scope_domain::repository::git::GitPoolPack,
) {
    assert!(
        main_pool_packs(state)
            .await
            .iter()
            .all(|listed| listed.id != pack.id)
    );
    if let Some(segment) = pack.storage.segment() {
        assert!(
            state
                .git_segment_store
                .restore_to(TEST_REPO_ID, segment, tokio::io::sink())
                .await
                .is_err()
        );
    }
}

pub(super) async fn forget_main_pool_packs(state: &AppState) {
    state
        .metadata
        .admin()
        .execute_for_tests("DELETE FROM scope_git_pool_packs WHERE request_id IS NULL")
        .await
        .unwrap();
}

async fn push_main_update(state: &AppState, source: &FsPath, label: &str, content: &str) -> String {
    fs::write(source.join("README.md"), content).unwrap();
    run_git(Some(source), &["add", "README.md"], "stage main update").unwrap();
    commit_all(source, label);
    let bare = clone_test_repo(source, &format!("{label}-bare"), true);
    let update = reviewed_update_from_staging_repo(
        state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &bare,
        &test_owner_id(),
        repo_config(ZoneId::parse("public").unwrap()),
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap();
    persist_test_update(state, update).await.unwrap();
    git_head_oid(source)
}

async fn accepted_head(state: &AppState) -> GitHead {
    find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
        .git_head
        .unwrap()
}

#[tokio::test]
async fn a_main_push_registers_an_inline_main_pool_pack_on_the_previous_head() {
    let (state, source, first_head) = published_git_fixture("main-pool-inline").await;
    let second_head =
        push_main_update(&state, &source, "main-pool-inline-update", "second\n").await;

    let listed = main_pool_packs(&state).await;
    assert_eq!(
        listed
            .iter()
            .map(|pack| (
                pack.first_sequence,
                pack.last_sequence,
                pack.head_oid.clone(),
                pack.prerequisites.clone()
            ))
            .collect::<Vec<_>>(),
        [
            (1, 1, first_head.clone(), Vec::new()),
            (2, 2, second_head, vec![first_head]),
        ]
    );
    let storage = state
        .metadata
        .repositories()
        .git_pool_pack_storage(
            TEST_REPO_ID,
            &listed
                .iter()
                .map(|pack| pack.id.clone())
                .collect::<Vec<_>>(),
        )
        .await
        .unwrap();
    assert_eq!(storage.len(), 2);
    assert!(
        storage
            .iter()
            .all(|(_, storage)| matches!(storage, GitPoolPackStorage::Inline { .. }))
    );
}

#[tokio::test]
async fn a_fresh_replica_restores_and_catches_up_main_from_the_pool() {
    let (state, source, first_head) = published_git_fixture("main-pool-replica").await;
    let replica = state.replica_for_tests();
    let incarnation = test_repo_incarnation();
    assert!(
        !replica
            .repository_engine
            .repository_path(&incarnation)
            .exists()
    );

    let restored = replica
        .repository_engine
        .materialize_repository(&replica, &incarnation, &accepted_head(&state).await)
        .await
        .unwrap();
    assert_eq!(
        git_stdout_text(
            &restored,
            &["rev-parse", DEFAULT_GIT_BRANCH],
            "read restored main"
        )
        .unwrap()
        .trim(),
        first_head
    );
    let midx = restored.join("objects/pack/multi-pack-index");
    assert!(!midx.exists());
    drop_first_readme_blob(&restored, &first_head);
    drop(restored);

    let second_head =
        push_main_update(&state, &source, "main-pool-replica-update", "second\n").await;
    let caught_up = replica
        .repository_engine
        .materialize_repository(&replica, &incarnation, &accepted_head(&state).await)
        .await
        .unwrap();
    assert_eq!(
        git_stdout_text(
            &caught_up,
            &["rev-parse", DEFAULT_GIT_BRANCH],
            "read caught-up main"
        )
        .unwrap()
        .trim(),
        second_head
    );
    assert_eq!(
        git_stdout_text(
            &caught_up,
            &["show", &format!("{DEFAULT_GIT_BRANCH}:README.md")],
            "read caught-up content"
        )
        .unwrap(),
        "second\n"
    );
    assert!(midx.exists());
    assert!(!connected(&caught_up));
    drop(caught_up);

    let third_head = push_main_update(&state, &source, "main-pool-replica-third", "third\n").await;
    let reader = replica
        .repository_engine
        .lease_repository(&incarnation)
        .unwrap();
    pack_objects(&source, &reader, &third_head);
    let refused = replica
        .repository_engine
        .materialize_repository(&replica, &incarnation, &accepted_head(&state).await)
        .await
        .unwrap_err();
    assert!(refused.operator_diagnostic().contains("in use"));
    assert_eq!(
        git_stdout_text(
            &reader,
            &["rev-parse", DEFAULT_GIT_BRANCH],
            "read held main"
        )
        .unwrap()
        .trim(),
        second_head
    );
    drop(reader);
    let restored = replica
        .repository_engine
        .materialize_repository(&replica, &incarnation, &accepted_head(&state).await)
        .await
        .unwrap();
    assert_eq!(
        git_stdout_text(
            &restored,
            &["rev-parse", DEFAULT_GIT_BRANCH],
            "read restored main"
        )
        .unwrap()
        .trim(),
        third_head
    );
    assert!(connected(&restored));
}

fn drop_first_readme_blob(repo: &FsPath, head: &str) {
    let blob = git_stdout_text(
        repo,
        &["rev-parse", &format!("{head}:README.md")],
        "read blob",
    )
    .unwrap();
    let objects = git_stdout_text(repo, &["rev-list", "--objects", head], "list objects").unwrap();
    let kept = objects
        .lines()
        .filter_map(|line| line.split(' ').next())
        .filter(|oid| *oid != blob.trim())
        .map(|oid| format!("{oid}\n"))
        .collect::<String>();
    let pack_dir = repo.join("objects/pack");
    let previous = fs::read_dir(&pack_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    git_command_output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["pack-objects", "-q"])
            .arg(pack_dir.join("pack")),
        Some(kept.as_bytes()),
    )
    .unwrap();
    for path in previous {
        fs::remove_file(path).unwrap();
    }
    assert!(!connected(repo));
}

fn pack_objects(source: &FsPath, repo: &FsPath, oids: &str) {
    git_command_output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(source)
            .args(["pack-objects", "-q"])
            .arg(repo.join("objects/pack/pack")),
        Some(format!("{oids}\n").as_bytes()),
    )
    .unwrap();
}

fn connected(repo: &FsPath) -> bool {
    run_git_output(
        Some(repo),
        &["fsck", "--connectivity-only", DEFAULT_GIT_BRANCH],
        "check connectivity",
    )
    .unwrap()
    .status
    .success()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prepared_main_push_does_not_block_another_push_and_then_fails_as_stale() {
    let (state, source, _first_head) = published_git_fixture("main-pool-held-push").await;
    let base = accepted_head(&state).await;
    let held_checkout = clone_test_repo(&source, "main-pool-held-push-checkout", false);
    commit_file(&held_checkout, "held.txt", "held\n");
    let held_staging = clone_test_repo(&held_checkout, "main-pool-held-push-staging", true);
    let mut held = reviewed_update_from_staging_repo(
        &state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &held_staging,
        &test_owner_id(),
        repo_config(ZoneId::parse("public").unwrap()),
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap();
    held.base_git_frontier = Some(Some(base.frontier()));
    let held_pack = held.staged_pack.pack.clone();
    let crate::git::pool_pack::LocalPoolPack::File(held_file) = &held.staged_pack.local else {
        panic!("a small main push stages an inline pool pack");
    };
    let held_local_pack = held_file.pack.clone();
    assert!(held_local_pack.exists());

    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    commit_file(&source, "other.txt", "other\n");
    configure_push_intent_header(&state, &source, &remote, &test_owner_id()).await;
    let pushing = source.to_path_buf();
    tokio::time::timeout(
        std::time::Duration::from_secs(60),
        tokio::task::spawn_blocking(move || {
            run_git(
                Some(&pushing),
                &["push", &remote, &format!("HEAD:{DEFAULT_GIT_BRANCH}")],
                "push a disjoint main update while another push is prepared",
            )
        }),
    )
    .await
    .expect("a prepared main push must not block another push")
    .unwrap()
    .unwrap();
    assert_eq!(
        live_file_content(&state, "/other.txt").await.as_deref(),
        Some("other\n")
    );

    let error = persist_test_update(&state, held).await.unwrap_err();
    assert_eq!(error.status(), StatusCode::CONFLICT);
    assert_eq!(
        error.into_public_message(),
        crate::git::import::STALE_MAIN_PUSH_ERROR
    );
    assert_pool_pack_discarded(&state, &held_pack).await;
    assert!(!held_local_pack.exists());
    assert_eq!(live_file_content(&state, "/held.txt").await, None);
    assert_eq!(main_pool_packs(&state).await.len(), 2);
}

pub(super) async fn compact_until_idle(state: &AppState) -> Vec<CompactionOutcome> {
    let mut outcomes = Vec::new();
    loop {
        let outcome = compact_one_git_repository(state).await.unwrap();
        if outcome == CompactionOutcome::NoJob {
            return outcomes;
        }
        outcomes.push(outcome);
        assert!(
            outcomes.len() <= 16,
            "compaction kept finding work: {outcomes:?}"
        );
    }
}

fn with_compaction_bucket(state: &AppState, bytes: usize) -> AppState {
    AppState {
        runtime_budgets: Arc::new(RuntimeBudgets::from_config(RuntimeBudgetConfig {
            git_storage_limits: scope_git::GitStorageLimits::new(bytes).unwrap(),
            ..Default::default()
        })),
        ..state.clone()
    }
}

async fn stored_bytes(state: &AppState, pack_id: &str) -> u64 {
    let [(_, storage)] = state
        .metadata
        .repositories()
        .git_pool_pack_storage(TEST_REPO_ID, &[pack_id.to_string()])
        .await
        .unwrap()
        .try_into()
        .unwrap();
    storage.stored_bytes()
}

#[tokio::test]
async fn pushes_after_a_frozen_main_pack_keep_compacting_and_replicas_read_complete_history() {
    let (state, source, _) = published_git_fixture("main-pool-frozen").await;
    let mut noise = vec![0_u8; 96 * 1024];
    getrandom::fill(&mut noise).unwrap();
    fs::write(source.join("large.bin"), &noise).unwrap();
    run_git(Some(&source), &["add", "large.bin"], "stage a large file").unwrap();
    push_main_update(&state, &source, "main-pool-frozen-large", "large\n").await;
    for push in 0..20 {
        push_main_update(
            &state,
            &source,
            &format!("main-pool-frozen-{push}"),
            &format!("push {push}\n"),
        )
        .await;
    }
    let before = main_pool_packs(&state).await;
    assert_eq!(before.len(), 22);
    let frozen = before[1].clone();
    let bucket = usize::try_from(stored_bytes(&state, &frozen.id).await * 2).unwrap();

    let outcomes = compact_until_idle(&with_compaction_bucket(&state, bucket)).await;

    assert!(
        outcomes.contains(&CompactionOutcome::Applied),
        "{outcomes:?}"
    );
    assert_eq!(outcomes.last(), Some(&CompactionOutcome::Drained));
    let after = main_pool_packs(&state).await;
    assert_eq!(after[1], frozen);
    assert!(after.len() <= 4, "{after:?}");
    assert_eq!(
        (
            after.first().unwrap().first_sequence,
            after.last().unwrap().last_sequence
        ),
        (1, 22)
    );
    assert!(
        compact_until_idle(&with_compaction_bucket(&state, bucket))
            .await
            .is_empty()
    );

    let replica = state.replica_for_tests();
    let restored = replica
        .repository_engine
        .materialize_repository(
            &replica,
            &test_repo_incarnation(),
            &accepted_head(&state).await,
        )
        .await
        .unwrap();
    let history = |repo: &FsPath| {
        git_stdout_text(
            repo,
            &["rev-list", "--objects", "HEAD"],
            "list complete main history",
        )
        .unwrap()
    };
    assert_eq!(history(&restored), history(&source));
    assert_eq!(
        git_stdout_text(
            &restored,
            &["cat-file", "-s", &format!("{DEFAULT_GIT_BRANCH}:large.bin")],
            "read the frozen pack's large file",
        )
        .unwrap()
        .trim(),
        noise.len().to_string()
    );
}
