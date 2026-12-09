use super::super::merge_commits::{commit_blocked_behind_held_lock, taken_while_committing};
use super::pipelined::{merge, start_owner_request};
use super::*;
use crate::git::projection_repo::{cached_projection_repo, projection_cache_key_for_head};
use crate::use_cases::request_merge::{PreparedForTests, prepare_request_merge};
use scope_domain::projection::project_graph;
use scope_git::ProjectionHead;
use std::time::Duration;

const HISTORY_FILES: usize = 120;
const HISTORY_COMMITS: usize = 21;
const HISTORY_TABLES: [&str; 4] = [
    "scope_logical_commits",
    "scope_file_changes",
    "scope_visibility_change_sets",
    "scope_visibility_changes",
];

fn history_path(index: usize) -> String {
    format!(
        "src/area-{}/module-{}/file-{index}.rs",
        index % 4,
        index % 12
    )
}

async fn grow_history(state: &AppState, source: &FsPath, label: &str) {
    let config = stored_repo(state).await.repo_config;
    for commit in 0..HISTORY_COMMITS {
        let edited = if commit == 0 {
            (0..HISTORY_FILES).collect::<Vec<_>>()
        } else {
            vec![commit, commit + 40, commit + 80]
        };
        for index in edited {
            let path = source.join(history_path(index));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("pub fn f{index}() -> u32 {{ {commit} }}\n")).unwrap();
        }
        run_git(Some(source), &["add", "-A"], "stage history").unwrap();
        commit_all(source, &format!("history {commit}"));
        let bare = clone_test_repo(source, &format!("{label}-history-{commit}"), true);
        let update = reviewed_update_from_staging_repo(
            state,
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &bare,
            &test_owner_id(),
            config.clone(),
            ReviewedUpdateMode::ReadyPush,
        )
        .await
        .unwrap();
        persist_test_update(state, update).await.unwrap();
    }
    let repo = stored_repo(state).await;
    assert!(repo.graph.commits.len() > HISTORY_COMMITS);
    assert!(repo.live_files.len() > HISTORY_FILES);
}

async fn hide_history(state: &AppState, hidden: bool) {
    for table in HISTORY_TABLES {
        let (from, to) = if hidden {
            (table.to_string(), format!("hidden_{table}"))
        } else {
            (format!("hidden_{table}"), table.to_string())
        };
        state
            .metadata
            .admin()
            .execute_for_tests(&format!("ALTER TABLE {from} RENAME TO {to}"))
            .await
            .unwrap();
    }
}

async fn request(state: &AppState, id: &str) -> scope_domain::requests::Request {
    state
        .metadata
        .requests()
        .request_by_id(id)
        .await
        .unwrap()
        .unwrap()
}

async fn prepare(state: &AppState, id: &str) -> Result<PreparedForTests, crate::error::ApiError> {
    prepare_request_merge(
        state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &test_owner_id(),
        &request(state, id).await,
    )
    .await
}

async fn merge_after_preparing(state: &AppState, id: &str, prepared: PreparedForTests) {
    prepared
        .prepared
        .staged_pack
        .discard(state, TEST_REPO_ID)
        .await;
    assert_merged(merge(state, id).await).await;
}

async fn within_a_minute<T, E: std::fmt::Debug>(event: impl Future<Output = Result<T, E>>) {
    tokio::time::timeout(Duration::from_secs(60), event)
        .await
        .unwrap()
        .unwrap();
}

async fn assert_merged(response: Response) {
    assert_eq!(
        expect_json(response, StatusCode::OK).await["request"]["state"],
        "Merged"
    );
}

async fn assert_projections_match_full_rebuild(state: &AppState) {
    let repo = stored_repo(state).await;
    let views = repo.repo_config.views();
    let stored = state
        .metadata
        .repositories()
        .stored_projections_for_tests(TEST_REPO_ID)
        .await
        .unwrap();
    for audience in [views.full(), &view("public"), &view("agent")] {
        assert!(stored.contains_key(audience), "{audience}: {stored:?}");
    }
    for (audience, stored) in &stored {
        assert_eq!(
            stored.repo_version, repo.record.content_version,
            "{audience}"
        );
        let projection = project_graph(&repo.graph, &repo.visibility_change_sets, views, audience);
        let mut rebuilt = ProjectionHead::default();
        rebuilt.apply(&projection.commits).unwrap();
        let mut directories = rebuilt.directories().unwrap();
        directories.sort_by(|left, right| left.path.cmp(&right.path));
        assert_eq!(stored.head_oid, rebuilt.oid, "{audience}");
        assert_eq!(
            stored.root_tree_oid,
            Some(rebuilt.root_tree_oid().unwrap()),
            "{audience}"
        );
        assert_eq!(stored.trees, directories, "{audience}");
    }
}

async fn assert_published(
    state: &AppState,
    audience: &ViewId,
    head_oid: &str,
    root_tree_oid: &str,
) {
    let repo = stored_repo(state).await;
    let published = cached_projection_repo(
        state,
        &repo.incarnation(),
        repo.repo_config.views(),
        audience,
        Some(head_oid),
    )
    .unwrap()
    .unwrap_or_else(|| panic!("{audience} projection at {head_oid} was not published"));
    assert_eq!(
        git_stdout_text(&published, &["rev-parse", "main^{tree}"], "published tree")
            .unwrap()
            .trim(),
        root_tree_oid
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_warm_merge_prepares_without_reading_repository_history() {
    let (state, _head, source) = git_views_fixture("warm-merge-prep").await;
    grow_history(&state, &source, "warm-merge-prep").await;
    let first = start_owner_request(
        &state,
        &source,
        "warm-first",
        &[("README.md", "first\n"), ("secret.md", "first secret\n")],
    )
    .await;
    assert_merged(merge(&state, &first).await).await;
    let second = start_owner_request(
        &state,
        &source,
        "warm-second",
        &[
            (&history_path(3), "pub fn three() {}\n"),
            (&history_path(77), "pub fn seventy_seven() {}\n"),
            ("src/area-1/module-1/new.rs", "pub fn new() {}\n"),
            ("README.md", "second\n"),
        ],
    )
    .await;

    hide_history(&state, true).await;
    let prepared = prepare(&state, &second).await;
    hide_history(&state, false).await;
    let prepared = prepared.unwrap();
    assert_eq!(prepared.projection_rebuilds, 0);
    let public = view("public");
    let prepared_public = prepared.anyone_heads[&public].clone();
    merge_after_preparing(&state, &second, prepared).await;

    let stored = state
        .metadata
        .repositories()
        .stored_projections_for_tests(TEST_REPO_ID)
        .await
        .unwrap();
    assert_eq!(stored[&public].head_oid, prepared_public);
    assert_projections_match_full_rebuild(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pipelined_batches_land_the_projections_a_full_rebuild_names() {
    let (state, _head, source) = git_views_fixture("pipelined-incremental").await;
    grow_history(&state, &source, "pipelined-incremental").await;
    let public_docs = config_with(
        vec![custom_view("agent", "Agent", &["public"])],
        &[("/src/**", "agent"), ("/docs/**", "public")],
    );
    expect_json(
        push_config(&state, &git_head_oid(&source), &public_docs).await,
        StatusCode::OK,
    )
    .await;
    let agent_request = start_agent_request(&state, "agent-incremental").await;
    let checkout = agent_checkout(&state, "pipelined-incremental-clone").await;
    checkout.commit(
        &[
            ("src/lib.rs", "pub fn lib() -> u8 { 5 }\n"),
            (&history_path(4), "pub fn four() {}\n"),
        ],
        "agent change",
    );
    let pushed = checkout.push("refs/heads/agent-incremental", &[]);
    assert!(
        pushed.status.success(),
        "{}",
        String::from_utf8_lossy(&pushed.stderr)
    );
    submit_request(router(state.clone()), &agent_request, &member_bearer()).await;
    let owner_first = start_owner_request(
        &state,
        &source,
        "owner-first",
        &[
            ("README.md", "owner first\n"),
            ("secret.md", "owner secret\n"),
        ],
    )
    .await;
    let owner_second = start_owner_request(
        &state,
        &source,
        "owner-second",
        &[
            (&history_path(2), "pub fn two() {}\n"),
            ("docs/notes.md", "notes\n"),
        ],
    )
    .await;

    let admin = state.metadata.admin();
    let held = admin
        .hold_repository_main_for_tests(TEST_REPO_ID)
        .await
        .unwrap();
    let agent = commit_blocked_behind_held_lock(
        admin.wait_for_aggregate_lock_waiter_for_tests(&held),
        merge(&state, &agent_request),
    )
    .await;
    let committer = state.merge_committer.clone();
    let mut speculations = committer.speculations();
    let speculated = *speculations.borrow_and_update();
    let mut submissions = committer.submissions();
    let submitted = *submissions.borrow_and_update();
    let first = taken_while_committing(&state, vec![merge(&state, &owner_first)])
        .await
        .pop()
        .unwrap();
    within_a_minute(speculations.wait_for(|count| *count > speculated)).await;
    let second = tokio::spawn(merge(&state, &owner_second));
    within_a_minute(submissions.wait_for(|count| *count > submitted + 1)).await;
    held.rollback().await.unwrap();
    for merged in [agent, first, second] {
        assert_merged(merged.await.unwrap()).await;
    }
    assert_eq!(*speculations.borrow(), speculated + 2);

    for (path, content) in [
        ("/README.md", "owner first\n"),
        ("/secret.md", "owner secret\n"),
        ("/src/lib.rs", "pub fn lib() -> u8 { 5 }\n"),
        ("/docs/notes.md", "notes\n"),
    ] {
        assert_eq!(
            live_file_content(&state, path).await.as_deref(),
            Some(content)
        );
    }
    assert_projections_match_full_rebuild(&state).await;
    let public = view("public");
    let stored = state
        .metadata
        .repositories()
        .stored_projections_for_tests(TEST_REPO_ID)
        .await
        .unwrap();
    assert_published(
        &state,
        &public,
        stored[&public].head_oid.as_deref().unwrap(),
        stored[&public].root_tree_oid.as_deref().unwrap(),
    )
    .await;
}

#[derive(Clone, Copy, Debug)]
enum CacheDamage {
    Evicted,
    DanglingMain,
    MissingRootTree,
    MissingBlob,
}

impl CacheDamage {
    fn apply(self, repo: &FsPath) {
        let object = |name: &str| {
            git_stdout_text(repo, &["rev-parse", name], "resolve a cached object")
                .unwrap()
                .trim()
                .to_string()
        };
        match self {
            Self::Evicted => fs::remove_dir_all(repo).unwrap(),
            Self::DanglingMain => fs::write(
                repo.join("refs/heads/main"),
                "1111111111111111111111111111111111111111\n",
            )
            .unwrap(),
            Self::MissingRootTree => remove_object(repo, &object("main^{tree}")),
            Self::MissingBlob => remove_object(repo, &object("main:README.md")),
        }
    }
}

fn remove_object(repo: &FsPath, oid: &str) {
    let objects = repo.join("objects");
    for entry in fs::read_dir(objects.join("pack")).unwrap() {
        let pack = entry.unwrap().path();
        if pack
            .extension()
            .is_some_and(|extension| extension == "pack")
        {
            let packed = fs::read(&pack).unwrap();
            fs::remove_file(&pack).unwrap();
            fs::remove_file(pack.with_extension("idx")).unwrap();
            let unpacked = std::process::Command::new("git")
                .arg("--git-dir")
                .arg(repo)
                .arg("unpack-objects")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    std::io::Write::write_all(&mut child.stdin.take().unwrap(), &packed)?;
                    child.wait()
                })
                .unwrap();
            assert!(unpacked.success());
        }
    }
    fs::remove_file(objects.join(&oid[..2]).join(&oid[2..])).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_or_damaged_projection_cache_rebuilds_the_same_projection() {
    let (state, _head, source) = git_views_fixture("cold-merge-prep").await;
    grow_history(&state, &source, "cold-merge-prep").await;
    let first =
        start_owner_request(&state, &source, "cold-first", &[("README.md", "first\n")]).await;
    assert_merged(merge(&state, &first).await).await;
    let second = start_owner_request(
        &state,
        &source,
        "cold-second",
        &[
            ("README.md", "second\n"),
            (&history_path(9), "pub fn nine() {}\n"),
        ],
    )
    .await;
    let public = view("public");

    let warm = prepare(&state, &second).await.unwrap();
    assert_eq!(warm.projection_rebuilds, 0);
    let warm_public = warm.anyone_heads[&public].clone();
    warm.prepared
        .staged_pack
        .discard(&state, TEST_REPO_ID)
        .await;

    let repo = stored_repo(&state).await;
    let persisted_public = state
        .metadata
        .repositories()
        .stored_projections_for_tests(TEST_REPO_ID)
        .await
        .unwrap()[&public]
        .head_oid
        .clone()
        .unwrap();
    let labels = repo
        .repo_config
        .views()
        .view_zones(&public)
        .into_iter()
        .collect::<Vec<_>>();
    let evicted = state.repository_engine.cache_root().join(format!(
        "{}.git",
        projection_cache_key_for_head(
            &repo.incarnation(),
            TEST_REPO_ID,
            &labels,
            Some(&persisted_public)
        )
    ));
    assert!(evicted.is_dir(), "{}", evicted.display());
    let pristine = tempfile::tempdir().unwrap();
    let pristine = pristine.path().join("projection.git");
    assert!(
        std::process::Command::new("cp")
            .arg("-a")
            .arg(&evicted)
            .arg(&pristine)
            .status()
            .unwrap()
            .success()
    );

    let mut cold = None;
    for damage in [
        CacheDamage::Evicted,
        CacheDamage::DanglingMain,
        CacheDamage::MissingRootTree,
        CacheDamage::MissingBlob,
    ] {
        if let Some(previous) = cold.take() {
            let PreparedForTests { prepared, .. } = previous;
            prepared.staged_pack.discard(&state, TEST_REPO_ID).await;
        }
        if evicted.exists() {
            fs::remove_dir_all(&evicted).unwrap();
        }
        assert!(
            std::process::Command::new("cp")
                .arg("-a")
                .arg(&pristine)
                .arg(&evicted)
                .status()
                .unwrap()
                .success()
        );
        damage.apply(&evicted);
        let prepared = prepare(&state, &second).await.unwrap();
        assert_eq!(prepared.projection_rebuilds, 1, "{damage:?}");
        assert_eq!(prepared.anyone_heads[&public], warm_public, "{damage:?}");
        assert!(!evicted.exists(), "{damage:?}");
        cold = Some(prepared);
    }
    merge_after_preparing(&state, &second, cold.unwrap()).await;
    let stored = state
        .metadata
        .repositories()
        .stored_projections_for_tests(TEST_REPO_ID)
        .await
        .unwrap();
    assert_eq!(stored[&public].head_oid, warm_public);
    assert_projections_match_full_rebuild(&state).await;
}
