use super::{
    fast_import::{self, git_identity, materialize, quote_path},
    *,
};
use crate::git::command::git_stdout_text;
use scope_vcs::{FileMode, blob_id};
use std::{path::Path, time::Duration};

fn entry(path: &str, bytes: &[u8]) -> ZoneEntry {
    ZoneEntry {
        path: ScopePath::parse(path).unwrap(),
        mode: FileMode::Regular,
        object_id: blob_id(bytes),
        size_bytes: bytes.len() as u64,
    }
}

fn commit(parent: Option<usize>, content: Content) -> Planned {
    Planned {
        git_ref: MAIN_GIT_REF.to_string(),
        parent,
        author: "tester".to_string(),
        time: 1,
        message: "change".to_string(),
        content,
    }
}

#[test]
fn request_refs_reject_unsafe_names() {
    assert!(valid_git_ref("refs/requests/feature/login"));
    assert!(valid_git_ref("refs/heads/scope/requests/req_1"));
    for unsafe_name in [
        "",
        "a..b",
        ".hidden",
        "x.lock",
        "a b",
        "a//b",
        "a/",
        "trailing.",
        "dot./child",
    ] {
        let git_ref = format!("{REQUEST_GIT_REF_PREFIX}{unsafe_name}");
        assert!(!valid_git_ref(&git_ref), "{git_ref}");
    }
    assert!(!valid_git_ref("heads/main"));
}

#[test]
fn nested_ref_names_conflict() {
    assert!(refs_conflict(
        "refs/requests/feat",
        "refs/requests/feat/sub"
    ));
    assert!(refs_conflict(
        "refs/requests/feat/sub",
        "refs/requests/feat"
    ));
    assert!(refs_conflict("refs/requests/feat", "refs/requests/feat"));
    assert!(!refs_conflict(
        "refs/requests/feat",
        "refs/requests/feature"
    ));
    assert!(!refs_conflict(
        MAIN_GIT_REF,
        "refs/heads/scope/requests/req_1"
    ));
}

#[test]
fn paths_are_quoted_for_fast_import() {
    let path = ScopePath::parse("/dir/we\"ird\\name").unwrap();
    assert_eq!(quote_path(&path), "\"dir/we\\\"ird\\\\name\"");
}

#[test]
fn identities_use_public_handles_or_the_scope_system_identity() {
    assert_eq!(git_identity("ada"), "ada <ada@users.noreply.scopevcs.com>");
    assert_eq!(
        git_identity("a<d>a\n x"),
        "adax <adax@users.noreply.scopevcs.com>"
    );
    for system in ["", "<>", " \t"] {
        assert_eq!(git_identity(system), "Scope <noreply@scopevcs.com>");
    }
}

#[test]
fn deletes_apply_before_upserts_when_a_file_becomes_a_directory() {
    let file = b"file\n".as_slice();
    let nested = b"nested\n".as_slice();
    let mut plan = Plan::default();
    let tree = Tree::from([(ScopePath::parse("/a").unwrap(), entry("/a", file))]);
    let root = plan.push(commit(None, Content::Full(tree)));
    let swap = vec![
        (
            ScopePath::parse("/a/b").unwrap(),
            Some(entry("/a/b", nested)),
        ),
        (ScopePath::parse("/a").unwrap(), None),
    ];
    plan.main_tip = Some(plan.push(commit(Some(root), Content::Edits(swap))));
    let blobs = Blobs::from([
        (blob_id(file), file.to_vec()),
        (blob_id(nested), nested.to_vec()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let (oids, _) = materialize(dir.path(), &plan, blobs, Duration::from_secs(30)).unwrap();
    assert_eq!(oids.len(), 2);
    let listed = git_stdout_text(
        &dir.path().join(BARE_REPO),
        &["ls-tree", "-r", "--name-only", MAIN_GIT_REF],
        "list exported tree",
    )
    .unwrap();
    assert_eq!(listed.trim(), "a/b");
}

fn published_commit(dir: &Path) -> Anchor {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    std::fs::write(dir.join("a"), "published\n").unwrap();
    git(&["add", "a"]);
    git(&["commit", "--quiet", "-m", "published"]);
    std::fs::write(dir.join("b"), "second\n").unwrap();
    git(&["add", "b"]);
    git(&["commit", "--quiet", "-m", "second"]);
    Anchor {
        oid: git(&["rev-parse", "HEAD"]).trim().to_string(),
        object: git(&["cat-file", "commit", "HEAD"]),
    }
}

#[test]
fn bridged_commits_extend_a_published_commit_without_its_history() {
    let source = tempfile::tempdir().unwrap();
    let anchor = published_commit(source.path());
    let (full, edit) = (b"full\n".as_slice(), b"edit\n".as_slice());
    let mut plan = Plan::default();
    let root = plan.push(commit(None, Content::Existing(anchor.clone(), None)));
    let tree = Tree::from([(ScopePath::parse("/a").unwrap(), entry("/a", full))]);
    let bridged = plan.push(commit(Some(root), Content::Full(tree)));
    let edits = vec![(ScopePath::parse("/c").unwrap(), Some(entry("/c", edit)))];
    plan.main_tip = Some(plan.push(commit(Some(bridged), Content::Edits(edits))));
    let blobs = Blobs::from([
        (blob_id(full), full.to_vec()),
        (blob_id(edit), edit.to_vec()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let timeout = Duration::from_secs(30);
    let (oids, invalid) = materialize(dir.path(), &plan, blobs.clone(), timeout).unwrap();
    assert_eq!(invalid, [(MAIN_GIT_REF.to_string(), anchor.oid.clone())]);
    assert_eq!(oids[0], anchor.oid);
    let repo = dir.path().join(BARE_REPO);
    let shallow = std::fs::read_to_string(repo.join("shallow")).unwrap();
    assert_eq!(shallow, format!("{}\n", anchor.oid));
    let read = |args: &[&str]| git_stdout_text(&repo, args, "read export").unwrap();
    let parents = read(&["rev-list", "--parents", "-n", "1", &oids[1]]);
    assert_eq!(parents.trim(), format!("{} {}", oids[1], anchor.oid));
    let parents = read(&["rev-list", "--parents", "-n", "1", &oids[2]]);
    assert_eq!(parents.trim(), format!("{} {}", oids[2], oids[1]));
    assert_eq!(read(&["ls-tree", "-r", "--name-only", &oids[2]]), "a\nc\n");
    assert_eq!(read(&["show", &format!("{}:a", oids[2])]), "full\n");

    let tampered = Anchor {
        object: anchor.object.replace("second", "forged"),
        ..anchor
    };
    plan.commits[root].content = Content::Existing(tampered, None);
    let dir = tempfile::tempdir().unwrap();
    assert!(materialize(dir.path(), &plan, blobs, timeout).is_err());
}

#[test]
fn parentless_anchors_never_mark_the_export_shallow() {
    let source = tempfile::tempdir().unwrap();
    let anchor = published_commit(source.path());
    let parent = anchor.first_parent().unwrap().to_string();
    assert!(anchor.has_parent());
    assert_eq!(anchor.tree().map(str::len), Some(40));
    let object = std::process::Command::new("git")
        .arg("-C")
        .arg(source.path())
        .args(["cat-file", "commit", &parent])
        .output()
        .unwrap();
    let root = Anchor {
        oid: parent,
        object: String::from_utf8(object.stdout).unwrap(),
    };
    assert!(!root.has_parent());
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join(BARE_REPO);
    fast_import::advertise(&repo, vec![root.clone()], Duration::from_secs(30)).unwrap();
    assert!(!repo.join("shallow").exists());
    let main = std::fs::read_to_string(repo.join("refs/heads/main")).unwrap();
    assert_eq!(main.trim(), root.oid);
}
