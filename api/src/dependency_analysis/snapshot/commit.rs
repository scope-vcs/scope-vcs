use super::{
    GIT_TIMEOUT, GitBlobTarget, MAX_FILES, Snapshot, SnapshotEntryFacts, check_cancellation,
    deterministic_failure, git, validate_entries, write_git_blobs,
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    content::SYMLINK_GIT_FILE_MODE, dependency_analysis::is_snapshot_materialized_input,
    repository::git::EMPTY_GIT_OID,
};
use scope_git_process::ProcessCancellation;
use std::{collections::BTreeMap, fs, path::Path};

const MAX_TREE_ENTRY_BYTES: usize = 4 * 1024 + 128;

#[derive(Debug, Eq, PartialEq)]
struct CommitTreeFile {
    path: String,
    git_file_mode: String,
    oid: String,
    size_bytes: u64,
}

pub(in crate::dependency_analysis) fn materialize_tree(
    scratch: &Path,
    repo: &Path,
    tree_ish: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    check_cancellation(cancellation)?;
    let files = if tree_ish == EMPTY_GIT_OID {
        Vec::new()
    } else {
        tree_files(repo, tree_ish, cancellation)?
    };
    validate_entries(files.iter().map(|file| SnapshotEntryFacts {
        path: &file.path,
        git_file_mode: &file.git_file_mode,
        size_bytes: file.size_bytes,
    }))?;
    let snapshot = Snapshot::create(scratch)?;
    let mut targets: BTreeMap<String, GitBlobTarget> = BTreeMap::new();
    let mut manifest = SnapshotManifest {
        files: Vec::with_capacity(files.len()),
    };
    for file in files {
        check_cancellation(cancellation)?;
        let materialized = is_snapshot_materialized_input(&file.path, file.size_bytes);
        if materialized {
            let path = snapshot.source.join(&file.path);
            let parent = path
                .parent()
                .ok_or_else(|| anyhow::anyhow!("snapshot file has no parent"))?;
            fs::create_dir_all(parent)?;
            let target = targets.entry(file.oid).or_insert_with(|| GitBlobTarget {
                size_bytes: file.size_bytes,
                paths: Vec::new(),
            });
            if target.size_bytes != file.size_bytes {
                anyhow::bail!("dependency source blob size does not match its tree entry");
            }
            target.paths.push(path);
        }
        manifest.files.push(SnapshotManifestEntry {
            path: file.path,
            size_bytes: file.size_bytes,
            materialized,
        });
    }
    write_git_blobs(repo, &targets, cancellation)?;
    write_snapshot_manifest(&snapshot.manifest, &manifest)?;
    snapshot.freeze()?;
    Ok(snapshot)
}

fn tree_files(
    repo: &Path,
    tree_ish: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Vec<CommitTreeFile>> {
    if tree_ish.len() != 40 || !tree_ish.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        anyhow::bail!("dependency snapshot tree has an invalid Git OID");
    }
    let output = git(
        Some(repo),
        &["ls-tree", "-r", "-l", "-z", "--full-tree", tree_ish],
        None,
        (MAX_FILES + 1) * MAX_TREE_ENTRY_BYTES,
        GIT_TIMEOUT,
        cancellation,
    )?;
    parse_commit_tree(&output)
}

fn parse_commit_tree(output: &[u8]) -> anyhow::Result<Vec<CommitTreeFile>> {
    let mut files = Vec::new();
    for entry in output
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let entry = std::str::from_utf8(entry)
            .map_err(|_| deterministic_failure("dependency snapshot path is not UTF-8"))?;
        let invalid = || anyhow::anyhow!("invalid Git tree entry");
        let (metadata, path) = entry.split_once('\t').ok_or_else(invalid)?;
        let mut fields = metadata.split_ascii_whitespace();
        let (Some(mode), Some(kind), Some(oid), Some(size), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(invalid());
        };
        if kind != "blob" || mode == SYMLINK_GIT_FILE_MODE {
            continue;
        }
        files.push(CommitTreeFile {
            path: path.to_owned(),
            git_file_mode: mode.to_owned(),
            oid: oid.to_owned(),
            size_bytes: size.parse().map_err(|_| invalid())?,
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_dependency_analyzer::discover_js_ts_roots;
    use scope_domain::dependency_graph::DependencyRootKind;
    use std::process::Command;

    fn run_git(worktree: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args([
                "-c",
                "user.name=Scope",
                "-c",
                "user.email=scope@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn commit_snapshots_materialize_workflows_so_their_roots_are_discovered() {
        let worktree = tempfile::tempdir().unwrap();
        let files = [
            (
                ".github/workflows/ci.yml",
                "jobs:\n  check:\n    steps:\n      - run: node tools/check.mjs\n",
            ),
            (".github/workflows/nested/skip.yml", "jobs: {}\n"),
            ("tools/check.mjs", "import './lib.mjs';\n"),
            ("tools/lib.mjs", "export {};\n"),
        ];
        for (path, contents) in files {
            let path = worktree.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        run_git(worktree.path(), &["init", "-q"]);
        run_git(worktree.path(), &["add", "-A"]);
        run_git(worktree.path(), &["commit", "-qm", "init"]);
        let commit = run_git(worktree.path(), &["rev-parse", "HEAD"]);
        let scratch = tempfile::tempdir().unwrap();

        let snapshot = materialize_tree(
            scratch.path(),
            &worktree.path().join(".git"),
            &commit,
            &ProcessCancellation::new(),
        )
        .unwrap();

        assert!(snapshot.source.join(".github/workflows/ci.yml").is_file());
        let roots = discover_js_ts_roots(&snapshot.source, Some(&snapshot.manifest), None).roots;
        assert!(roots.iter().any(|root| root.path == "tools/check.mjs"
            && root.kind == DependencyRootKind::Workflow
            && root.source == ".github/workflows/ci.yml"));
        let nested = ".github/workflows/nested/skip.yml";
        assert!(snapshot.source.join(nested).is_file());
        assert!(
            !roots
                .iter()
                .any(|root| root.path == nested || root.source == nested)
        );
    }

    #[test]
    fn commit_tree_keeps_regular_blobs_and_skips_symlinks_and_submodules() {
        let output = b"100644 blob aaaa       12\tsrc/a b.ts\0\
120000 blob dddd        9\tsrc/link.ts\0\
160000 commit bbbb       -\tvendor/lib\0\
100755 blob cccc        3\trun.sh\0";

        assert_eq!(
            parse_commit_tree(output).unwrap(),
            [
                CommitTreeFile {
                    path: "src/a b.ts".into(),
                    git_file_mode: "100644".into(),
                    oid: "aaaa".into(),
                    size_bytes: 12,
                },
                CommitTreeFile {
                    path: "run.sh".into(),
                    git_file_mode: "100755".into(),
                    oid: "cccc".into(),
                    size_bytes: 3,
                },
            ]
        );
        assert!(parse_commit_tree(b"100644 blob aaaa\tsrc/a.ts\0").is_err());
        assert!(
            parse_commit_tree(b"100644 blob aaaa 1\tsrc/\xff.ts\0")
                .unwrap_err()
                .is::<super::super::DeterministicSnapshotError>()
        );
    }
}
