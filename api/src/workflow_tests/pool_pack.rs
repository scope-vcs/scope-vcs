use super::*;
use crate::git::{
    pool_install::{fetch_pack, install_fetched},
    pool_pack::{PoolPackRevision, StagedPoolPack, stage_pool_pack},
    test_repo::TestRepo,
};
use scope_domain::repository::git::{GitPoolPack, GitPoolPackOwner, GitPoolPackStorage};
use scope_git::GitStorageLimits;
use scope_git_process::ProcessCancellation;
use sha2::{Digest, Sha256};
use std::{process::Command, time::Duration};

const PACK_OBJECTS_LOG: &str = "SCOPE_POOL_PACK_OBJECTS_LOG";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_pack_runs_pack_objects_once_whether_it_stays_inline_or_spills_to_a_segment() {
    let Some(log) = std::env::var_os(PACK_OBJECTS_LOG).map(PathBuf::from) else {
        rerun_with_counting_git(
            "workflow_tests::pool_pack::a_pool_pack_runs_pack_objects_once_whether_it_stays_inline_or_spills_to_a_segment",
        );
        return;
    };
    let state = git_test_state_with_repo();
    let source = TestRepo::init();
    fs::write(source.join("small.txt"), "small\n").unwrap();
    source.commit_all("small");
    let small = source.oid("HEAD");
    fs::write(source.join("large.bin"), incompressible(1536 * 1024)).unwrap();
    source.commit_all("large");
    let large = source.oid("HEAD");
    let restored = tempfile::tempdir().unwrap();
    run_git(
        None,
        &["init", "--bare", restored.path().to_string_lossy().as_ref()],
        "initializing restore target",
    )
    .unwrap();

    let inline = counted(&log, stage(&state, &source, &small, &[]))
        .await
        .unwrap();
    assert!(matches!(
        inline.pack.storage,
        GitPoolPackStorage::Inline { .. }
    ));
    assert_restores(&state, restored.path(), &inline.pack).await;
    inline.finish(&state).await;

    let segment = counted(&log, stage(&state, &source, &large, &[&small]))
        .await
        .unwrap();
    let GitPoolPackStorage::Segment(stored) = &segment.pack.storage else {
        panic!("a pack over the inline limit spills to a segment");
    };
    assert!(stored.plaintext_bytes > 1024 * 1024);
    assert_restores(&state, restored.path(), &segment.pack).await;
    segment.finish(&state).await;

    let limited = with_budgets(
        &state,
        RuntimeBudgetConfig {
            git_storage_limits: GitStorageLimits::new(64).unwrap(),
            ..Default::default()
        },
    );
    for (head, prerequisites) in [(&small, &[][..]), (&large, &[&small][..])] {
        let error = counted(&log, stage(&limited, &source, head, prerequisites))
            .await
            .err()
            .unwrap();
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    let saturated = with_budgets(
        &state,
        RuntimeBudgetConfig {
            git_segment_ingest_concurrency: 0,
            ..Default::default()
        },
    );
    let error = counted(&log, stage(&saturated, &source, &large, &[&small]))
        .await
        .err()
        .unwrap();
    assert_eq!(error.status(), StatusCode::TOO_MANY_REQUESTS);
    let inline = counted(&log, stage(&saturated, &source, &small, &[]))
        .await
        .unwrap();
    assert!(matches!(
        inline.pack.storage,
        GitPoolPackStorage::Inline { .. }
    ));
    inline.finish(&saturated).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_pack_over_the_storage_limit_is_too_large_even_when_segment_ingest_is_saturated() {
    let state = with_budgets(
        &git_test_state_with_repo(),
        RuntimeBudgetConfig {
            git_storage_limits: GitStorageLimits::new(512 * 1024).unwrap(),
            git_segment_ingest_concurrency: 0,
            ..Default::default()
        },
    );
    let source = TestRepo::init();
    fs::write(source.join("large.bin"), incompressible(1536 * 1024)).unwrap();
    source.commit_all("large");
    let large = source.oid("HEAD");

    let error = stage(&state, &source, &large, &[]).await.err().unwrap();

    assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

fn rerun_with_counting_git(test_name: &str) {
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let shim = tempfile::tempdir().unwrap();
    let log = shim.path().join("pack-objects.log");
    let script = shim.path().join("git");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = pack-objects ]; then echo >> \"${PACK_OBJECTS_LOG}\"; break; fi\ndone\nexec '{}' \"$@\"\n",
            git.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut paths = vec![shim.path().to_path_buf()];
    paths.extend(std::env::split_paths(&path));
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(PACK_OBJECTS_LOG, &log)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn counted<T>(log: &FsPath, staged: impl Future<Output = T>) -> T {
    let invocations = || {
        fs::read_to_string(log)
            .map(|log| log.lines().count())
            .unwrap_or(0)
    };
    let before = invocations();
    let staged = staged.await;
    assert_eq!(invocations() - before, 1, "git pack-objects invocations");
    staged
}

async fn stage(
    state: &AppState,
    source: &TestRepo,
    head: &str,
    prerequisites: &[&String],
) -> Result<StagedPoolPack, crate::error::ApiError> {
    stage_pool_pack(
        state,
        TEST_REPO_ID,
        source,
        PoolPackRevision {
            owner: GitPoolPackOwner::Main {
                first_sequence: 1,
                last_sequence: 1,
            },
            head_oid: head.to_string(),
            prerequisites: prerequisites.iter().map(|oid| oid.to_string()).collect(),
        },
    )
    .await
}

async fn assert_restores(state: &AppState, objects: &FsPath, pack: &GitPoolPack) {
    let fetched = fetch_pack(&state.git_segment_store, &test_repo_incarnation(), pack)
        .await
        .unwrap();
    install_fetched(
        objects.to_path_buf(),
        fetched,
        Duration::from_secs(30),
        &ProcessCancellation::new(),
    )
    .await
    .unwrap();
    run_git(
        Some(objects),
        &["rev-list", "--objects", &pack.head_oid],
        "walking the restored pool pack",
    )
    .unwrap();
}

fn with_budgets(state: &AppState, config: RuntimeBudgetConfig) -> AppState {
    let mut state = state.clone();
    state.runtime_budgets = Arc::new(RuntimeBudgets::from_config(config));
    state
}

fn incompressible(bytes: usize) -> Vec<u8> {
    let mut block = Sha256::digest(b"pool pack");
    let mut content = Vec::with_capacity(bytes);
    while content.len() < bytes {
        content.extend_from_slice(&block);
        block = Sha256::digest(block);
    }
    content.truncate(bytes);
    content
}
