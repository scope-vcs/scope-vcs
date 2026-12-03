use scope_domain::{
    policy::Policy,
    projection::NativeCommitLabels,
    views::{Views, ZoneId},
};
use std::{fs, path::Path, process::Command};

use scope_domain::{content_ref::ContentRef, policy::ScopePath};

use super::*;

fn agent() -> ZoneId {
    ZoneId::parse("agent").unwrap()
}

fn labels() -> NativeCommitLabels {
    NativeCommitLabels::new([], Policy::new(agent()), Views::builtin())
}

fn deadline() -> Instant {
    Instant::now() + crate::runtime_budgets::RuntimeBudgets::default_git_command_timeout()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Original Author")
        .env("GIT_AUTHOR_EMAIL", "original@example.test")
        .env("GIT_COMMITTER_NAME", "Different Committer")
        .env("GIT_COMMITTER_EMAIL", "committer@example.test")
        .env("GIT_AUTHOR_DATE", "2001-02-03T04:05:06+00:00")
        .env("GIT_COMMITTER_DATE", "2002-03-04T05:06:07+00:00")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

fn init_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "--quiet"]);
    repo
}

fn native(repo: &Path, oid: String, changed_paths: &[&str]) -> NativeRequestCommit {
    NativeRequestCommit {
        tree_oid: git(repo, &["show", "-s", "--format=%T", &oid]),
        parent_oids: git(repo, &["show", "-s", "--format=%P", &oid])
            .split_ascii_whitespace()
            .map(str::to_string)
            .collect(),
        oid,
        changed_paths: changed_paths
            .iter()
            .map(|path| ScopePath::parse(format!("/{path}")).unwrap())
            .collect(),
    }
}

fn blob_oid(repo: &Path, commit: &str, path: &str) -> String {
    git(repo, &["rev-parse", &format!("{commit}:{path}")])
}

#[test]
fn reads_original_author_time_message_and_root_blob() {
    let repo = init_repo();
    fs::write(repo.path().join("root.txt"), b"root content\n").unwrap();
    git(repo.path(), &["add", "."]);
    let tree = git(repo.path(), &["write-tree"]);
    let oid = git(
        repo.path(),
        &["commit-tree", &tree, "-m", "  leading subject\n\nbody  "],
    );
    let commit = native(repo.path(), oid.clone(), &["root.txt"]);
    let details =
        inspect_native_request_commit(repo.path(), &labels(), &commit, deadline()).unwrap();
    assert_eq!(details.author, "Original Author <original@example.test>");
    assert_eq!(details.message, "  leading subject\n\nbody  ");
    assert_eq!(details.occurred_at_unix, 1_015_218_367);
    assert_eq!(details.changes.len(), 1);
    let change = &details.changes[0];
    assert!(change.old_content.is_none());
    assert_eq!(change.label, agent());
    let blob = change.new_content.as_ref().unwrap();
    let expected_oid = blob_oid(repo.path(), &oid, "root.txt");
    assert_eq!(blob.git_oid, expected_oid);
    assert_eq!(blob.content_ref, ContentRef::git_blob(&expected_oid));
    assert_eq!(blob.sha256, expected_oid);
    assert_eq!(blob.git_file_mode, "100644");
    assert_eq!(blob.size_bytes, 13);
}

#[test]
fn merge_uses_first_parent_blobs_independently_of_safety_paths() {
    let repo = init_repo();
    for (path, text) in [
        ("edit.txt", "before\n"),
        ("gone.txt", "deleted\n"),
        ("tool.sh", "echo ok\n"),
    ] {
        fs::write(repo.path().join(path), text).unwrap();
    }
    git(repo.path(), &["add", "."]);
    let tree = git(repo.path(), &["write-tree"]);
    let first = git(repo.path(), &["commit-tree", &tree, "-m", "first"]);
    fs::write(repo.path().join("side.txt"), "side\n").unwrap();
    git(repo.path(), &["add", "."]);
    let side_tree = git(repo.path(), &["write-tree"]);
    let side = git(
        repo.path(),
        &["commit-tree", &side_tree, "-p", &first, "-m", "side"],
    );
    fs::write(repo.path().join("edit.txt"), "after\n").unwrap();
    fs::remove_file(repo.path().join("gone.txt")).unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["update-index", "--chmod=+x", "tool.sh"]);
    let merge_tree = git(repo.path(), &["write-tree"]);
    let merge = git(
        repo.path(),
        &[
            "commit-tree",
            &merge_tree,
            "-p",
            &first,
            "-p",
            &side,
            "-m",
            "merge",
        ],
    );
    let commit = native(
        repo.path(),
        merge.clone(),
        &["edit.txt", "gone.txt", "tool.sh"],
    );
    assert_eq!(commit.parent_oids, vec![first.clone(), side]);
    let mut tool_is_public = Policy::new(agent());
    tool_is_public
        .add_rule(
            scope_domain::policy::LabelRule {
                path: ScopePath::parse("/tool.sh").unwrap(),
                zone: scope_domain::views::ZoneId::parse("public").unwrap(),
            },
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    let agent_request_labels = NativeCommitLabels::new(
        [(
            ScopePath::parse("/edit.txt").unwrap(),
            ZoneId::parse("public").unwrap(),
        )],
        tool_is_public,
        Views::builtin(),
    );
    let details =
        inspect_native_request_commit(repo.path(), &agent_request_labels, &commit, deadline())
            .unwrap();
    assert_eq!(details.changes.len(), 4);
    let changes = details
        .changes
        .iter()
        .map(|change| (change.path.as_str(), change))
        .collect::<BTreeMap<_, _>>();
    let edit = changes["/edit.txt"];
    assert_eq!(
        edit.old_content.as_ref().unwrap().git_oid,
        blob_oid(repo.path(), &first, "edit.txt")
    );
    assert_eq!(
        edit.new_content.as_ref().unwrap().git_oid,
        blob_oid(repo.path(), &merge, "edit.txt")
    );
    let deletion = changes["/gone.txt"];
    let deleted_blob = deletion.old_content.as_ref().unwrap();
    assert_eq!(
        deleted_blob.git_oid,
        blob_oid(repo.path(), &first, "gone.txt")
    );
    assert_eq!(deleted_blob.size_bytes, 8);
    assert!(deletion.new_content.is_none());
    let executable = changes["/tool.sh"];
    assert_eq!(
        executable.old_content.as_ref().unwrap().git_file_mode,
        "100644"
    );
    assert_eq!(
        executable.new_content.as_ref().unwrap().git_file_mode,
        "100755"
    );
    assert_eq!(
        executable.old_content.as_ref().unwrap().git_oid,
        executable.new_content.as_ref().unwrap().git_oid
    );
    assert!(changes["/side.txt"].old_content.is_none());
    assert_eq!(
        changes["/side.txt"]
            .new_content
            .as_ref()
            .unwrap()
            .size_bytes,
        5
    );
    assert_eq!(
        details
            .changes
            .iter()
            .map(|change| (change.path.as_str(), change.label.as_str()))
            .collect::<Vec<_>>(),
        [
            ("/edit.txt", "public"),
            ("/gone.txt", "agent"),
            ("/side.txt", "agent"),
            ("/tool.sh", "public"),
        ]
    );
}

#[test]
fn rejects_changed_recorded_tree_parents_or_commit_identity() {
    let repo = init_repo();
    let tree = git(repo.path(), &["write-tree"]);
    let oid = git(repo.path(), &["commit-tree", &tree, "-m", "empty"]);
    let commit = native(repo.path(), oid.clone(), &[]);
    assert!(
        inspect_native_request_commit(repo.path(), &labels(), &commit, deadline())
            .unwrap()
            .changes
            .is_empty()
    );
    let mut wrong_tree = commit.clone();
    wrong_tree.tree_oid = "0".repeat(40);
    assert!(
        inspect_native_request_commit(repo.path(), &labels(), &wrong_tree, deadline()).is_err()
    );
    let mut wrong_parents = commit.clone();
    wrong_parents.parent_oids.push(oid);
    assert!(
        inspect_native_request_commit(repo.path(), &labels(), &wrong_parents, deadline()).is_err()
    );
    let mut abbreviated = commit;
    abbreviated.oid.truncate(12);
    assert!(
        inspect_native_request_commit(repo.path(), &labels(), &abbreviated, deadline()).is_err()
    );
}

#[test]
fn reads_non_utf8_author_and_message_from_native_git_object() {
    let repo = init_repo();
    let tree = git(repo.path(), &["write-tree"]);
    let mut object = format!("tree {tree}\nauthor Original ").into_bytes();
    object.extend_from_slice(b"\xff <original@example.test> 1700000000 +0000\ncommitter Committer <committer@example.test> 1700000001 +0000\n\n  Subject \xfe\n\nbody  \n");
    fs::write(repo.path().join("commit-object"), object).unwrap();
    let oid = git(
        repo.path(),
        &["hash-object", "-t", "commit", "-w", "commit-object"],
    );
    let commit = native(repo.path(), oid, &[]);
    let details =
        inspect_native_request_commit(repo.path(), &labels(), &commit, deadline()).unwrap();
    assert_eq!(details.author, "Original � <original@example.test>");
    assert_eq!(details.message, "  Subject �\n\nbody  ");
    assert_eq!(details.occurred_at_unix, 1_700_000_001);
    assert!(details.changes.is_empty());
}

#[test]
fn exhausted_request_deadline_stops_further_commit_inspection() {
    let repo = init_repo();
    let tree = git(repo.path(), &["write-tree"]);
    let oid = git(repo.path(), &["commit-tree", &tree, "-m", "empty"]);
    let commit = native(repo.path(), oid, &[]);
    let started = Instant::now();
    let shared_deadline = started + std::time::Duration::from_millis(100);
    let error = (0..10_000)
        .find_map(|_| {
            inspect_native_request_commit(repo.path(), &labels(), &commit, shared_deadline).err()
        })
        .expect("the shared deadline must stop the commit loop");
    assert_eq!(error.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn a_retired_control_file_stays_readable_in_history_but_cannot_be_pushed_again() {
    let repo = init_repo();
    fs::create_dir_all(repo.path().join(".scope/runs")).unwrap();
    fs::write(
        repo.path().join(".scope/runs/checks.yml"),
        b"name: Checks\n",
    )
    .unwrap();
    git(repo.path(), &["add", "."]);
    let added_tree = git(repo.path(), &["write-tree"]);
    let added = git(repo.path(), &["commit-tree", &added_tree, "-m", "add"]);
    git(repo.path(), &["rm", "--quiet", "-r", "-f", ".scope"]);
    fs::write(repo.path().join("README.md"), b"readme\n").unwrap();
    git(repo.path(), &["add", "."]);
    let removed_tree = git(repo.path(), &["write-tree"]);
    let removed = git(
        repo.path(),
        &["commit-tree", &removed_tree, "-p", &added, "-m", "remove"],
    );

    for (oid, paths) in [
        (&added, &[".scope/runs/checks.yml"][..]),
        (&removed, &[".scope/runs/checks.yml", "README.md"][..]),
    ] {
        let commit = native(repo.path(), oid.clone(), paths);
        let details =
            inspect_native_request_commit(repo.path(), &labels(), &commit, deadline()).unwrap();
        assert_eq!(details.changes.len(), paths.len());
    }
    crate::git::import::validate_pushed_commit_range(repo.path(), Some(&added), &removed).unwrap();
    let refused =
        crate::git::import::validate_pushed_commit_range(repo.path(), None, &added).unwrap_err();
    assert_eq!(refused.status(), axum::http::StatusCode::BAD_REQUEST);
}
