use super::{
    fast_import::{FastImport, git_identity, materialize, quote_path},
    *,
};
use crate::git::command::git_stdout_text;
use scope_vcs::{FileMode, blob_id};
use std::time::Duration;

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
fn identities_strip_angle_brackets() {
    assert_eq!(git_identity("user_<1>"), "user_1 <user_1@scope.invalid>");
    assert_eq!(git_identity("<>"), "scope <scope@scope.invalid>");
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
    let marks = materialize(
        dir.path(),
        FastImport::new(&plan, blobs),
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(marks.len(), 4);
    let listed = git_stdout_text(
        &dir.path().join(BARE_REPO),
        &["ls-tree", "-r", "--name-only", MAIN_GIT_REF],
        "list exported tree",
    )
    .unwrap();
    assert_eq!(listed.trim(), "a/b");
}
