use super::*;
use crate::git::import::{git_changed_tree_entries_until, validate_pushed_commit_range};
use scope_domain::views::ViewId;
use std::process::Command;

const LARGE_REPOSITORY_FILE_BYTES: u64 = 24 * 1024 * 1024;
const LARGE_REPOSITORY_FILE_COUNT: usize = 5;

fn add_shared_large_files(repo: &FsPath) {
    let first_path = repo.join("large-0.bin");
    let large = fs::File::create(&first_path).unwrap();
    large.set_len(LARGE_REPOSITORY_FILE_BYTES).unwrap();
    drop(large);
    for index in 1..LARGE_REPOSITORY_FILE_COUNT {
        fs::hard_link(&first_path, repo.join(format!("large-{index}.bin"))).unwrap();
    }
    run_git(Some(repo), &["add", "."], "add large files").unwrap();
}

#[test]
fn pushed_tree_rejects_case_insensitive_dot_git_from_a_raw_tree_object() {
    let repo = temp_git_repo("reserved-dot-git-test");
    fs::write(repo.join("README.md"), "hello").unwrap();
    run_git(Some(&repo), &["add", "README.md"], "stage readme").unwrap();
    commit_all(&repo, "initial");
    let mut root_entries = git_stdout_text(&repo, &["ls-tree", "HEAD"], "read root tree")
        .unwrap()
        .into_bytes();
    let malicious_blob = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo.as_ref())
            .arg("hash-object")
            .arg("-w")
            .arg("--stdin"),
        Some(b"malicious"),
    )
    .unwrap();
    root_entries.extend_from_slice(
        format!(
            "100644 blob {}\t.GiT\n",
            String::from_utf8(malicious_blob).unwrap().trim()
        )
        .as_bytes(),
    );
    let tree = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo.as_ref())
            .arg("mktree"),
        Some(&root_entries),
    )
    .unwrap();
    let commit = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo.as_ref())
            .arg("commit-tree")
            .arg(String::from_utf8(tree).unwrap().trim())
            .env("GIT_AUTHOR_NAME", "Scope Test")
            .env("GIT_AUTHOR_EMAIL", "scope-test@example.test")
            .env("GIT_COMMITTER_NAME", "Scope Test")
            .env("GIT_COMMITTER_EMAIL", "scope-test@example.test"),
        Some(b"crafted reserved path\n"),
    )
    .unwrap();
    let commit = String::from_utf8(commit).unwrap();

    let error = validate_pushed_tree(&repo, commit.trim()).unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(error.public_message().contains("reserved .git component"));
}

#[tokio::test]
async fn receive_pack_rejects_nested_windows_device_path_before_durable_side_effects() {
    let state = test_state_with_repo();
    let repo = temp_git_repo("reserved-windows-device-test");
    fs::write(repo.join("README.md"), "hello").unwrap();
    run_git(Some(&repo), &["add", "README.md"], "stage readme").unwrap();
    commit_all(&repo, "initial");
    let parent = git_stdout_text(&repo, &["rev-parse", "HEAD"], "read parent commit")
        .unwrap()
        .trim()
        .to_string();
    let malicious_blob = git_object_from_stdin(&repo, &["hash-object", "-w", "--stdin"], b"bad");
    let nested_tree = git_object_from_stdin(
        &repo,
        &["mktree"],
        format!("100644 blob {malicious_blob}\tCON.txt\n").as_bytes(),
    );
    let mut root_entries = git_stdout_text(&repo, &["ls-tree", "HEAD"], "read root tree")
        .unwrap()
        .into_bytes();
    root_entries.extend_from_slice(format!("040000 tree {nested_tree}\tdocs\n").as_bytes());
    let root_tree = git_object_from_stdin(&repo, &["mktree"], &root_entries);
    let commit = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo.as_ref())
            .arg("commit-tree")
            .arg(root_tree)
            .arg("-p")
            .arg(parent)
            .env("GIT_AUTHOR_NAME", "Scope Test")
            .env("GIT_AUTHOR_EMAIL", "scope-test@example.test")
            .env("GIT_COMMITTER_NAME", "Scope Test")
            .env("GIT_COMMITTER_EMAIL", "scope-test@example.test"),
        Some(b"crafted Windows device path\n"),
    )
    .unwrap();
    let commit = String::from_utf8(commit).unwrap().trim().to_string();
    run_git(
        Some(&repo),
        &["update-ref", "refs/heads/main", &commit],
        "install crafted commit",
    )
    .unwrap();
    let object_count = state.test_object_backend.object_count();
    let refs = git_refs(&repo).unwrap();
    let metadata = serde_json::to_value(
        find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .unwrap(),
    )
    .unwrap();

    let error = reviewed_update_from_staging_repo(
        &state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &repo,
        &test_owner_id(),
        repo_config(ViewId::parse("public").unwrap()),
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(
        error
            .public_message()
            .contains("reserved Windows device name")
    );
    assert_eq!(state.test_object_backend.object_count(), object_count);
    assert_eq!(git_refs(&repo).unwrap(), refs);
    assert_eq!(
        serde_json::to_value(
            find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
                .await
                .unwrap()
        )
        .unwrap(),
        metadata
    );
}

#[tokio::test]
async fn receive_pack_rejects_windows_device_path_removed_before_the_new_head() {
    let state = test_state_with_repo();
    let repo = temp_git_repo("intermediate-windows-device-test");
    fs::write(repo.join("README.md"), "hello").unwrap();
    run_git(Some(&repo), &["add", "README.md"], "stage readme").unwrap();
    commit_all(&repo, "initial");
    fs::write(repo.join("CON.txt"), "transient").unwrap();
    run_git(Some(&repo), &["add", "CON.txt"], "stage reserved path").unwrap();
    commit_all(&repo, "add reserved path");
    run_git(Some(&repo), &["rm", "CON.txt"], "remove reserved path").unwrap();
    commit_all(&repo, "remove reserved path");

    let error = reviewed_update_from_staging_repo(
        &state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &repo,
        &test_owner_id(),
        repo_config(ViewId::parse("public").unwrap()),
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(
        error
            .public_message()
            .contains("reserved Windows device name")
    );
    assert_eq!(state.test_object_backend.object_count(), 0);
}

#[test]
fn pushed_tree_rejects_gitlinks_instead_of_dropping_them() {
    let repo = temp_git_repo("gitlink-test");
    fs::write(repo.join("README.md"), "hello").unwrap();
    run_git(Some(&repo), &["add", "README.md"], "add readme").unwrap();
    commit_all(&repo, "initial");
    let commit = git_stdout_text(&repo, &["rev-parse", "HEAD"], "read head")
        .unwrap()
        .trim()
        .to_string();
    run_git(
        Some(&repo),
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{commit},vendor/submodule"),
        ],
        "add gitlink",
    )
    .unwrap();
    commit_all(&repo, "add gitlink");

    let error = validate_pushed_tree(&repo, "HEAD").unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(
        error
            .public_message()
            .contains("unsupported Git tree entry")
    );
}

#[test]
fn oversized_binary_push_names_path_and_limit() {
    let repo = temp_git_repo("oversized-binary-test");
    let large_path = repo.join("video.bin");
    let large = fs::File::create(&large_path).unwrap();
    large
        .set_len((MAX_PENDING_IMPORT_BLOB_BYTES + 1) as u64)
        .unwrap();
    drop(large);
    run_git(Some(&repo), &["add", "video.bin"], "add oversized binary").unwrap();
    commit_all(&repo, "oversized binary");

    let error = validate_pushed_tree(&repo, "HEAD").unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(error.public_message().contains("video.bin"));
    assert!(
        error
            .public_message()
            .contains(&MAX_PENDING_IMPORT_BLOB_BYTES.to_string())
    );
}

#[tokio::test]
async fn pushed_delta_does_not_cap_total_changed_bytes() {
    let state = test_state_with_repo();
    replace_test_repo(&state, repo_with_readme(&state)).await;
    let staging_repo = published_staging_repo(&state).await;
    let clone = clone_test_repo(&staging_repo, "large-delta-clone", false);
    add_shared_large_files(&clone);
    commit_all(&clone, "large delta");
    run_git(
        Some(&clone),
        &["push", "origin", DEFAULT_GIT_BRANCH],
        "push large delta",
    )
    .unwrap();

    let update = reviewed_update_from_staging_repo(
        &state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        &staging_repo,
        &test_owner_id(),
        repo_config(ViewId::parse("public").unwrap()),
        ReviewedUpdateMode::ReadyPush,
    )
    .await
    .unwrap();

    let large_changes = update
        .changes
        .iter()
        .filter(|change| change.path.as_str().starts_with("/large-"))
        .collect::<Vec<_>>();
    assert_eq!(large_changes.len(), LARGE_REPOSITORY_FILE_COUNT);
    assert_eq!(
        large_changes
            .iter()
            .filter_map(|change| change.content.as_ref())
            .map(|content| content.size_bytes)
            .sum::<u64>(),
        LARGE_REPOSITORY_FILE_BYTES * LARGE_REPOSITORY_FILE_COUNT as u64
    );
    crate::git::storage::remove_dir_if_exists(&staging_repo).unwrap();
}

#[test]
fn pushed_tree_rejects_paths_scope_would_normalize_or_git_cannot_serve() {
    validate_pushed_file_path("docs/read me.md").unwrap();
    for path in [
        "README.md ",
        "dir\\file.txt",
        "line\nbreak.txt",
        "./README.md",
        "docs/../README.md",
        ".git/config",
        "vendor/.GIT/index",
        ".scope/repo.json",
    ] {
        let error = validate_pushed_file_path(path).unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    }
}

fn git_object_from_stdin(repo: &FsPath, args: &[&str], stdin: &[u8]) -> String {
    let output = git_command_output(
        Command::new("git").arg("-C").arg(repo).args(args),
        Some(stdin),
    )
    .unwrap();
    String::from_utf8(output).unwrap().trim().to_string()
}

#[test]
fn a_tree_with_more_than_ten_thousand_files_validates_and_imports() {
    let repo = temp_git_repo("wide-tree-validation");
    let blob = git_object_from_stdin(&repo, &["hash-object", "-w", "--stdin"], b"wide\n");
    let entries = (0..10_001)
        .map(|index| format!("100644 blob {blob}\tfile-{index}.txt\n"))
        .collect::<String>();
    let tree = git_object_from_stdin(&repo, &["mktree"], entries.as_bytes());
    let commit = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo.as_ref())
            .args(["commit-tree", &tree])
            .env("GIT_AUTHOR_NAME", "Scope Test")
            .env("GIT_AUTHOR_EMAIL", "scope-test@example.test")
            .env("GIT_COMMITTER_NAME", "Scope Test")
            .env("GIT_COMMITTER_EMAIL", "scope-test@example.test"),
        Some(b"wide tree\n"),
    )
    .unwrap();
    let commit = String::from_utf8(commit).unwrap();

    validate_pushed_commit_range(&repo, None, commit.trim()).unwrap();
    let changes = git_changed_tree_entries_until(
        &repo,
        None,
        commit.trim(),
        std::time::Instant::now() + std::time::Duration::from_secs(60),
    )
    .unwrap();

    assert_eq!(changes.len(), 10_001);
}

fn commit_object(repo: &FsPath, tree: &str, parents: &[&str]) -> String {
    let mut args = vec!["commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    let output = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(&args)
            .env("GIT_AUTHOR_NAME", "Scope Test")
            .env("GIT_AUTHOR_EMAIL", "scope-test@example.test")
            .env("GIT_COMMITTER_NAME", "Scope Test")
            .env("GIT_COMMITTER_EMAIL", "scope-test@example.test"),
        Some(b"range validation\n"),
    )
    .unwrap();
    String::from_utf8(output).unwrap().trim().to_string()
}

fn readme_base(repo: &FsPath) -> (String, String) {
    let readme = git_object_from_stdin(repo, &["hash-object", "-w", "--stdin"], b"hello\n");
    let tree = git_object_from_stdin(
        repo,
        &["mktree"],
        format!("100644 blob {readme}\tREADME.md\n").as_bytes(),
    );
    let base = commit_object(repo, &tree, &[]);
    (readme, base)
}

fn range_error_through_intermediate(repo: &FsPath, entry: &str) -> crate::error::ApiError {
    let (readme, base) = readme_base(repo);
    let readme_entry = format!("100644 blob {readme}\tREADME.md\n");
    let with_entry = git_object_from_stdin(
        repo,
        &["mktree"],
        format!("{readme_entry}{entry}").as_bytes(),
    );
    let added = commit_object(repo, &with_entry, &[&base]);
    let base_tree = git_object_from_stdin(repo, &["mktree"], readme_entry.as_bytes());
    let removed = commit_object(repo, &base_tree, &[&added]);
    validate_pushed_commit_range(repo, Some(&base), &removed).unwrap_err()
}

#[test]
fn a_gitlink_added_and_removed_inside_the_range_is_rejected() {
    let repo = temp_git_repo("range-gitlink");
    let (_, base) = readme_base(&repo);
    let error =
        range_error_through_intermediate(&repo, &format!("160000 commit {base}\tvendored\n"));
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(error.public_message().contains("unsupported Git file mode"));
}

#[test]
fn an_oversized_blob_added_and_removed_inside_the_range_is_rejected() {
    let repo = temp_git_repo("range-oversized");
    let large = repo.join("large.bin");
    fs::File::create(&large)
        .unwrap()
        .set_len((MAX_PENDING_IMPORT_BLOB_BYTES + 1) as u64)
        .unwrap();
    let blob = git_object_from_stdin(&repo, &["hash-object", "-w", large.to_str().unwrap()], b"");
    let error =
        range_error_through_intermediate(&repo, &format!("100644 blob {blob}\tlarge.bin\n"));
    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(
        error
            .public_message()
            .contains(&MAX_PENDING_IMPORT_BLOB_BYTES.to_string())
    );
}

#[test]
fn a_merge_that_adds_an_invalid_path_is_rejected() {
    let repo = temp_git_repo("range-evil-merge");
    let (readme, base) = readme_base(&repo);
    let side_blob = git_object_from_stdin(&repo, &["hash-object", "-w", "--stdin"], b"side\n");
    let readme_entry = format!("100644 blob {readme}\tREADME.md\n");
    let side_tree = git_object_from_stdin(
        &repo,
        &["mktree"],
        format!("{readme_entry}100644 blob {side_blob}\tside.txt\n").as_bytes(),
    );
    let side = commit_object(&repo, &side_tree, &[&base]);
    let merged_tree = git_object_from_stdin(
        &repo,
        &["mktree"],
        format!("{readme_entry}100644 blob {side_blob}\tside.txt\n100644 blob {side_blob}\t.GiT\n")
            .as_bytes(),
    );
    let merge = commit_object(&repo, &merged_tree, &[&base, &side]);

    let error = validate_pushed_commit_range(&repo, Some(&base), &merge).unwrap_err();

    assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    assert!(error.public_message().contains("reserved .git component"));
}
