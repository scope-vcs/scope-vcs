use super::*;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(30);

fn git(repo: &FsPath, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("--git-dir").arg(repo).args(args);
    for role in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{role}_NAME"), "scope");
        command.env(format!("GIT_{role}_EMAIL"), "scope@example.com");
    }
    let output = git_command_output_with_timeout(&mut command, Some(Vec::new()), LIMIT).unwrap();
    String::from_utf8(output).unwrap().trim().to_string()
}

fn assert_matches_git(repo: &FsPath, refs: &BTreeMap<String, String>, shallow: Option<&str>) {
    let expected = git_receive_pack_advertisement(repo, "owner").unwrap().body;
    let listing = receive_pack_listing(refs, shallow).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&listing),
        String::from_utf8_lossy(&expected)
    );
}

#[test]
fn push_listings_match_what_git_sends_byte_for_byte() {
    let folder = tempfile::tempdir().unwrap();
    let repo = folder.path().join("repo.git");
    init_bare(&repo, LIMIT).unwrap();
    assert_matches_git(&repo, &BTreeMap::new(), None);

    let tree = git(&repo, &["mktree"]);
    let root = git(&repo, &["commit-tree", &tree, "-m", "root"]);
    let tip = git(&repo, &["commit-tree", &tree, "-p", &root, "-m", "tip"]);
    let refs = [
        ("refs/requests/b", &root),
        ("refs/requests/a-b", &tip),
        ("refs/requests/a", &root),
        ("refs/heads/main", &tip),
    ]
    .map(|(git_ref, oid)| (git_ref.to_string(), oid.clone()))
    .into_iter()
    .collect::<BTreeMap<_, _>>();
    for (git_ref, oid) in &refs {
        git(&repo, &["update-ref", git_ref, oid]);
    }
    assert_matches_git(&repo, &refs, None);

    std::fs::write(repo.join("shallow"), format!("{tip}\n")).unwrap();
    assert_matches_git(&repo, &refs, Some(&tip));
}
