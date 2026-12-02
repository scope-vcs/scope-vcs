use super::{
    GIT_TIMEOUT, GitBlobTarget, MAX_FILES, Snapshot, SnapshotEntryFacts, check_cancellation,
    deterministic_failure, git, validate_entries, write_git_blobs,
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    content::SYMLINK_GIT_FILE_MODE, dependency_analysis::is_analyzer_input,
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

pub(in crate::dependency_analysis) fn materialize_commit(
    scratch: &Path,
    repo: &Path,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    check_cancellation(cancellation)?;
    let files = if commit_oid == EMPTY_GIT_OID {
        Vec::new()
    } else {
        commit_tree_files(repo, commit_oid, cancellation)?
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
        let materialized = is_analyzer_input(&file.path);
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

fn commit_tree_files(
    repo: &Path,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Vec<CommitTreeFile>> {
    if commit_oid.len() != 40 || !commit_oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        anyhow::bail!("dependency snapshot commit has an invalid Git OID");
    }
    let output = git(
        Some(repo),
        &["ls-tree", "-r", "-l", "-z", "--full-tree", commit_oid],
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
