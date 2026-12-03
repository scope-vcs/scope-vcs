use super::*;
use scope_domain::views::{ViewId, ZoneId};
use scope_domain::{
    content::SourceBlob,
    content_ref::ContentRef,
    policy::ScopePath,
    projection::{ProjectedChange, ProjectedCommit},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);

#[test]
fn generated_projection_identity_matches_git_for_nested_modes_and_deletion() {
    let readme = blob(b"readme", "100644");
    let script = blob(b"#!/bin/sh\necho scope\n", "100755");
    let replacement = blob(b"replacement", "100644");
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            generated_commit(
                "one",
                None,
                "Initial projection",
                vec![
                    change("/README.md", Some(readme.clone())),
                    change("/tools/run", Some(script.clone())),
                ],
            ),
            generated_commit(
                "two",
                Some("one"),
                "Update projection",
                vec![
                    change("/README.md", None),
                    change("/docs/guide.txt", Some(replacement.clone())),
                ],
            ),
        ],
    };

    let expected = materialize_with_git(
        &projection,
        &[
            (&readme, b"readme"),
            (&script, b"#!/bin/sh\necho scope\n"),
            (&replacement, b"replacement"),
        ],
    );
    assert_eq!(
        projection_head_oid(&projection).unwrap(),
        Some(expected.clone())
    );
    let private_projection = Projection {
        view_key: ViewId::parse("private").unwrap(),
        ..projection
    };
    assert_eq!(
        projection_head_oid(&private_projection).unwrap(),
        Some(expected)
    );
}

#[test]
fn preserved_and_mixed_projection_identity_matches_git() {
    let base_blob = blob(b"base", "100644");
    let native_blob = blob(b"native", "100644");
    let final_blob = blob(b"final", "100755");
    let base = generated_commit(
        "base",
        None,
        "Base projection",
        vec![change("/file", Some(base_blob.clone()))],
    );
    let native_as_generated = generated_commit(
        "native-generated",
        Some("base"),
        "Native projection",
        vec![change("/file", Some(native_blob.clone()))],
    );
    let generated_native_projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![base.clone(), native_as_generated],
    };
    let base_oid = projection_head_oid(&Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![base.clone()],
    })
    .unwrap()
    .unwrap();
    let native_oid = projection_head_oid(&generated_native_projection)
        .unwrap()
        .unwrap();
    let native_tree_oid = tree_oid(&[("file", &native_blob)]);
    let native = ProjectedCommit {
        projected_id: native_oid.clone(),
        logical_commit_id: "native".to_string(),
        visibility_change_set_id: None,
        parent_projected_id: Some("base".to_string()),
        author: None,
        message: "Native projection".to_string(),
        changes: vec![change("/file", Some(native_blob.clone()))],
        materialization: ProjectionMaterialization::PreserveGitCommit {
            oid: native_oid.clone(),
            parent_oids: vec![base_oid],
            tree_oid: native_tree_oid,
        },
    };
    let preserved = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![base.clone(), native.clone()],
    };
    let blobs = [
        (&base_blob, b"base".as_slice()),
        (&native_blob, b"native".as_slice()),
        (&final_blob, b"final".as_slice()),
    ];

    assert_eq!(
        projection_head_oid(&preserved).unwrap(),
        Some(materialize_with_git(&preserved, &blobs))
    );

    let mixed = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            base,
            native,
            generated_commit(
                "final",
                Some("native"),
                "Final projection",
                vec![change("/bin/run", Some(final_blob.clone()))],
            ),
        ],
    };
    assert_eq!(
        projection_head_oid(&mixed).unwrap(),
        Some(materialize_with_git(&mixed, &blobs))
    );
    let commit_oids = projection_commit_oids(&mixed).unwrap();
    assert_eq!(
        commit_oids[..2],
        projection_commit_oids(&preserved).unwrap()
    );
    assert_eq!(commit_oids[1], native_oid);
    assert_eq!(
        commit_oids.last().cloned(),
        projection_head_oid(&mixed).unwrap()
    );
}

#[test]
fn file_directory_transitions_validate_the_complete_commit_delta() {
    let nested = blob(b"nested", "100644");
    let flat = blob(b"flat", "100644");
    let replacement = blob(b"replacement", "100644");
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            generated_commit(
                "base",
                None,
                "Base",
                vec![change("/a/file", Some(nested.clone()))],
            ),
            generated_commit(
                "to-file",
                Some("base"),
                "Directory to file",
                vec![change("/a", Some(flat.clone())), change("/a/file", None)],
            ),
            generated_commit(
                "to-directory",
                Some("to-file"),
                "File to directory",
                vec![
                    change("/a/file", Some(replacement.clone())),
                    change("/a", None),
                ],
            ),
        ],
    };
    let blobs = [
        (&nested, b"nested".as_slice()),
        (&flat, b"flat".as_slice()),
        (&replacement, b"replacement".as_slice()),
    ];

    assert_eq!(
        projection_head_oid(&projection).unwrap(),
        Some(materialize_with_git(&projection, &blobs))
    );
}

#[test]
fn a_head_resumed_from_ancestor_trees_names_the_same_commits_as_a_full_replay() {
    let readme = blob(b"readme", "100644");
    let script = blob(b"#!/bin/sh\n", "100755");
    let link = blob(b"../target", "120000");
    let nested = blob(b"nested", "100644");
    let commits = vec![
        generated_commit(
            "base",
            None,
            "Base",
            vec![
                change("/README.md", Some(readme.clone())),
                change("/src/bin/run", Some(script.clone())),
                change("/src/lib/deep/mod.rs", Some(nested.clone())),
                change("/docs/guide.md", Some(readme.clone())),
                change("/docs/link", Some(link.clone())),
                change("/assets/img/logo", Some(readme)),
            ],
        ),
        generated_commit(
            "edit",
            Some("base"),
            "Modify, add, and prune",
            vec![
                change("/src/lib/deep/mod.rs", None),
                change("/src/bin/run", Some(nested)),
                change("/src/bin/new/tool", Some(script)),
            ],
        ),
        generated_commit(
            "swap",
            Some("edit"),
            "Directory to file",
            vec![
                change("/docs/guide.md", None),
                change("/docs/link", None),
                change("/docs", Some(link)),
            ],
        ),
    ];
    let full = ProjectionHead::default().apply_each(&commits).unwrap();

    let mut base = ProjectionHead::default();
    base.apply(&commits[..1]).unwrap();
    let stored = base.directories().unwrap();
    let touched = commits[1..]
        .iter()
        .flat_map(|commit| &commit.changes)
        .map(|change| &change.path)
        .collect::<Vec<_>>();
    let ancestors = projection_tree_ancestors(touched).unwrap();
    let loaded = stored
        .iter()
        .filter(|directory| ancestors.contains(&directory.path))
        .cloned()
        .collect::<Vec<_>>();
    assert!(loaded.len() < stored.len());
    let root_tree_oid = base.root_tree_oid().unwrap();
    let mut resumed =
        ProjectionHead::resume(base.oid.clone(), Some(&root_tree_oid), loaded).unwrap();
    assert_eq!(resumed.apply_each(&commits[1..]).unwrap(), full[1..]);
    let mut replayed = ProjectionHead::default();
    replayed.apply(&commits).unwrap();
    let mut written = resumed.directories().unwrap();
    written.extend(
        stored
            .into_iter()
            .filter(|directory| !ancestors.contains(&directory.path)),
    );
    let mut expected = replayed.directories().unwrap();
    written.sort_by(|left, right| left.path.cmp(&right.path));
    expected.sort_by(|left, right| left.path.cmp(&right.path));
    assert_eq!(written, expected);

    let unloaded = ProjectionHead::resume(
        base.oid.clone(),
        Some(&root_tree_oid),
        base.directories()
            .unwrap()
            .into_iter()
            .filter(|directory| directory.path.is_empty()),
    );
    assert_eq!(
        unloaded.unwrap().apply(&commits[1..2]).unwrap_err(),
        ProjectionIdentityError::StoredTreeNotLoaded {
            path: "src/lib/deep/mod.rs".to_string()
        }
    );
    let mut tampered = base.directories().unwrap();
    tampered
        .iter_mut()
        .find(|directory| directory.path == "src")
        .unwrap()
        .entries
        .push(0);
    assert!(matches!(
        ProjectionHead::resume(base.oid.clone(), Some(&root_tree_oid), tampered),
        Err(ProjectionIdentityError::StoredTreeMismatch { .. })
    ));
}

#[test]
fn a_head_loading_trees_between_deltas_keeps_its_own_edits_and_matches_a_full_replay() {
    let readme = blob(b"readme", "100644");
    let nested = blob(b"nested", "100644");
    let edited = blob(b"edited", "100644");
    let commits = vec![
        generated_commit(
            "base",
            None,
            "Base",
            vec![
                change("/README.md", Some(readme.clone())),
                change("/src/lib/deep/mod.rs", Some(nested.clone())),
                change("/src/lib/other.rs", Some(nested)),
                change("/docs/guide/intro.md", Some(readme)),
            ],
        ),
        generated_commit(
            "first",
            Some("base"),
            "Edit src",
            vec![change("/src/lib/deep/mod.rs", Some(edited.clone()))],
        ),
        generated_commit(
            "second",
            Some("first"),
            "Edit src and docs",
            vec![
                change("/src/lib/other.rs", Some(edited.clone())),
                change("/docs/guide/intro.md", Some(edited)),
            ],
        ),
    ];
    let full = ProjectionHead::default().apply_each(&commits).unwrap();
    let mut base = ProjectionHead::default();
    base.apply(&commits[..1]).unwrap();
    let stored = base.directories().unwrap();
    let root_tree_oid = base.root_tree_oid().unwrap();
    let ancestors_of = |commit: &ProjectedCommit| {
        projection_tree_ancestors(commit.changes.iter().map(|change| &change.path)).unwrap()
    };
    let rows_for = |directories: &BTreeSet<String>| {
        stored
            .iter()
            .filter(|directory| directories.contains(&directory.path))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut head = ProjectionHead::resume(
        base.oid.clone(),
        Some(&root_tree_oid),
        rows_for(&ancestors_of(&commits[1])),
    )
    .unwrap();
    assert_eq!(head.apply_each(&commits[1..2]).unwrap(), full[1..2]);

    let second = ancestors_of(&commits[2]);
    let unloaded = head.unloaded_directories(&second);
    assert_eq!(
        unloaded,
        BTreeSet::from(["docs".to_string(), "docs/guide".to_string()])
    );
    head.load(rows_for(&second)).unwrap();
    assert_eq!(head.apply_each(&commits[2..]).unwrap(), full[2..]);
    assert!(head.unloaded_directories(&second).is_empty());

    let mut moved = ProjectionHead::resume(
        base.oid.clone(),
        Some(&root_tree_oid),
        rows_for(&BTreeSet::from([String::new()])),
    )
    .unwrap();
    let mut tampered = rows_for(&BTreeSet::from(["docs".to_string()]));
    tampered[0].entries.push(0);
    assert!(matches!(
        moved.load(tampered),
        Err(ProjectionIdentityError::StoredTreeMismatch { .. })
    ));
}

#[test]
fn a_resumed_head_rejects_a_root_tree_that_differs_from_the_recorded_root() {
    let commits = vec![generated_commit(
        "base",
        None,
        "Base",
        vec![
            change("/README.md", Some(blob(b"readme", "100644"))),
            change("/src/lib.rs", Some(blob(b"lib", "100644"))),
        ],
    )];
    let mut base = ProjectionHead::default();
    base.apply(&commits).unwrap();
    let root_tree_oid = base.root_tree_oid().unwrap();
    let mut corrupted = base.directories().unwrap();
    let root = corrupted
        .iter_mut()
        .find(|directory| directory.path.is_empty())
        .unwrap();
    let readme = b"README.md\0";
    let oid_start = root
        .entries
        .windows(readme.len())
        .position(|window| window == readme)
        .unwrap()
        + readme.len();
    root.entries[oid_start] ^= 0xff;

    for root_tree_oid in [Some(root_tree_oid.as_str()), None] {
        assert_eq!(
            ProjectionHead::resume(base.oid.clone(), root_tree_oid, corrupted.clone()).err(),
            Some(ProjectionIdentityError::StoredTreeMismatch {
                path: String::new()
            })
        );
    }
    assert!(ProjectionHead::resume(base.oid.clone(), None, base.directories().unwrap()).is_err());
    let mut resumed = ProjectionHead::resume(
        base.oid.clone(),
        Some(&root_tree_oid),
        base.directories().unwrap(),
    )
    .unwrap();
    assert_eq!(resumed.root_tree_oid().unwrap(), root_tree_oid);
}

#[test]
fn preserved_merge_allows_a_side_parent_outside_the_projection_sequence() {
    let content = blob(b"content", "100644");
    let base = generated_commit(
        "base",
        None,
        "Base",
        vec![change("/file", Some(content.clone()))],
    );
    let base_oid = projection_head_oid(&Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![base.clone()],
    })
    .unwrap()
    .unwrap();
    let merge_oid = "1111111111111111111111111111111111111111";
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            base,
            ProjectedCommit {
                projected_id: merge_oid.to_string(),
                logical_commit_id: "native-merge".to_string(),
                visibility_change_set_id: None,
                parent_projected_id: Some(base_oid.clone()),
                author: None,
                message: "Native merge".to_string(),
                changes: Vec::new(),
                materialization: ProjectionMaterialization::PreserveGitCommit {
                    oid: merge_oid.to_string(),
                    parent_oids: vec![
                        base_oid,
                        "2222222222222222222222222222222222222222".to_string(),
                    ],
                    tree_oid: tree_oid(&[("file", &content)]),
                },
            },
        ],
    };

    assert_eq!(
        projection_head_oid(&projection).unwrap(),
        Some(merge_oid.to_string())
    );
}

#[test]
fn empty_projection_has_no_canonical_head() {
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: Vec::new(),
    };

    assert_eq!(projection_head_oid(&projection).unwrap(), None);
}

#[test]
fn preserved_commit_must_match_the_projected_tree() {
    let content = blob(b"content", "100644");
    let base = generated_commit("base", None, "Base", vec![change("/file", Some(content))]);
    let base_oid = projection_head_oid(&Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![base.clone()],
    })
    .unwrap()
    .unwrap();
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            base,
            ProjectedCommit {
                projected_id: "1111111111111111111111111111111111111111".to_string(),
                logical_commit_id: "native".to_string(),
                visibility_change_set_id: None,
                parent_projected_id: Some("base".to_string()),
                author: None,
                message: "Native".to_string(),
                changes: Vec::new(),
                materialization: ProjectionMaterialization::PreserveGitCommit {
                    oid: "1111111111111111111111111111111111111111".to_string(),
                    parent_oids: vec![base_oid],
                    tree_oid: "2222222222222222222222222222222222222222".to_string(),
                },
            },
        ],
    };

    assert_eq!(
        projection_head_oid(&projection).unwrap_err(),
        ProjectionIdentityError::PreservedCommitTreeMismatch
    );
}

#[test]
fn preserved_history_cannot_skip_the_current_projected_head() {
    let content = blob(b"content", "100644");
    let first = generated_commit(
        "first",
        None,
        "First",
        vec![change("/file", Some(content.clone()))],
    );
    let second = generated_commit("second", Some("first"), "Second", Vec::new());
    let first_oid = projection_head_oid(&Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![first.clone()],
    })
    .unwrap()
    .unwrap();
    let skipped_head = "3333333333333333333333333333333333333333";
    let projection = Projection {
        repo_id: "owner/repo".to_string(),
        view_key: ViewId::parse("public").unwrap(),
        commits: vec![
            first,
            second,
            ProjectedCommit {
                projected_id: skipped_head.to_string(),
                logical_commit_id: "native".to_string(),
                visibility_change_set_id: None,
                parent_projected_id: Some("second".to_string()),
                author: None,
                message: "Native".to_string(),
                changes: Vec::new(),
                materialization: ProjectionMaterialization::PreserveGitCommit {
                    oid: skipped_head.to_string(),
                    parent_oids: vec![first_oid],
                    tree_oid: tree_oid(&[("file", &content)]),
                },
            },
        ],
    };

    assert_eq!(
        projection_head_oid(&projection).unwrap_err(),
        ProjectionIdentityError::PreservedHistoryNotDescendant
    );
}

fn blob(bytes: &[u8], mode: &str) -> SourceBlob {
    let oid = git_object_oid("blob", bytes);
    SourceBlob {
        content_ref: ContentRef::blob_sha256(format!("sha-{oid}")),
        sha256: format!("sha-{oid}"),
        git_oid: oid,
        git_file_mode: mode.to_string(),
        size_bytes: bytes.len() as u64,
    }
}

fn change(path: &str, new_content: Option<SourceBlob>) -> ProjectedChange {
    ProjectedChange {
        path: ScopePath::parse(path).unwrap(),
        new_content,
        label: ZoneId::parse("public").unwrap(),
    }
}

fn generated_commit(
    id: &str,
    parent: Option<&str>,
    message: &str,
    changes: Vec<ProjectedChange>,
) -> ProjectedCommit {
    ProjectedCommit {
        projected_id: id.to_string(),
        logical_commit_id: id.to_string(),
        visibility_change_set_id: None,
        parent_projected_id: parent.map(str::to_string),
        author: None,
        message: message.to_string(),
        changes,
        materialization: ProjectionMaterialization::Generate,
    }
}

fn tree_oid(files: &[(&str, &SourceBlob)]) -> String {
    let mut tree = Tree::default();
    for (path, blob) in files {
        tree.insert(
            path,
            TreeFile {
                mode: blob.git_file_mode.clone(),
                oid: parse_oid(&blob.git_oid, "test blob").unwrap(),
            },
        )
        .unwrap();
    }
    hex::encode(tree.oid().unwrap())
}

fn materialize_with_git(projection: &Projection, blobs: &[(&SourceBlob, &[u8])]) -> String {
    let root = fixture_root();
    let repo = root.join("repo.git");
    let index = root.join("index");
    run(
        Command::new("git").arg("init").arg("--bare").arg(&repo),
        None,
    );

    let content_by_oid = blobs
        .iter()
        .map(|(blob, bytes)| (blob.git_oid.clone(), *bytes))
        .collect::<BTreeMap<_, _>>();
    for (oid, bytes) in &content_by_oid {
        let actual = output(
            Command::new("git")
                .arg("--git-dir")
                .arg(&repo)
                .arg("hash-object")
                .arg("-w")
                .arg("--stdin"),
            Some(bytes),
            None,
        );
        assert_eq!(actual.trim(), oid);
    }

    let mut visible = BTreeMap::<String, SourceBlob>::new();
    let mut parent: Option<String> = None;
    for commit in &projection.commits {
        for change in &commit.changes {
            let path = change.path.as_str().trim_start_matches('/').to_string();
            match &change.new_content {
                Some(blob) => {
                    visible.insert(path, blob.clone());
                }
                None => {
                    visible.remove(&path);
                }
            }
        }
        run(
            Command::new("git")
                .arg("--git-dir")
                .arg(&repo)
                .arg("read-tree")
                .arg("--empty"),
            Some(&index),
        );
        for (path, blob) in &visible {
            run(
                Command::new("git")
                    .arg("--git-dir")
                    .arg(&repo)
                    .arg("update-index")
                    .arg("--add")
                    .arg("--cacheinfo")
                    .arg(format!("{},{},{}", blob.git_file_mode, blob.git_oid, path)),
                Some(&index),
            );
        }
        let tree = output(
            Command::new("git")
                .arg("--git-dir")
                .arg(&repo)
                .arg("write-tree"),
            None,
            Some(&index),
        );
        let mut command = Command::new("git");
        command
            .arg("--git-dir")
            .arg(&repo)
            .arg("commit-tree")
            .arg(tree.trim())
            .env("GIT_AUTHOR_NAME", GENERATED_COMMIT_NAME)
            .env("GIT_AUTHOR_EMAIL", GENERATED_COMMIT_EMAIL)
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
            .env("GIT_COMMITTER_NAME", GENERATED_COMMIT_NAME)
            .env("GIT_COMMITTER_EMAIL", GENERATED_COMMIT_EMAIL)
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z");
        match &commit.materialization {
            ProjectionMaterialization::Generate => {
                if let Some(parent) = &parent {
                    command.arg("-p").arg(parent.trim());
                }
            }
            ProjectionMaterialization::PreserveGitCommit {
                oid,
                parent_oids,
                tree_oid,
            } => {
                assert_eq!(tree.trim(), tree_oid);
                for parent_oid in parent_oids {
                    command.arg("-p").arg(parent_oid);
                }
                let actual = output(
                    &mut command,
                    Some(format!("{}\n", commit.message).as_bytes()),
                    None,
                );
                assert_eq!(actual.trim(), oid);
                parent = Some(actual);
                continue;
            }
        }
        parent = Some(output(
            &mut command,
            Some(format!("{}\n", commit.message).as_bytes()),
            None,
        ));
    }
    let head = parent.unwrap().trim().to_string();
    fs::remove_dir_all(root).unwrap();
    head
}

fn fixture_root() -> PathBuf {
    let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "scope-git-projection-identity-{}-{sequence}",
        std::process::id()
    ));
    if root.exists() {
        fs::remove_dir_all(&root).unwrap();
    }
    fs::create_dir_all(&root).unwrap();
    root
}

fn run(command: &mut Command, index: Option<&Path>) {
    let output = command_output(command, None, index);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn output(command: &mut Command, input: Option<&[u8]>, index: Option<&Path>) -> String {
    let output = command_output(command, input, index);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn command_output(
    command: &mut Command,
    input: Option<&[u8]>,
    index: Option<&Path>,
) -> std::process::Output {
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(input) = input {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(input).unwrap();
    }
    child.wait_with_output().unwrap()
}
