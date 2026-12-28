use super::git;
use crate::{
    error::{ApiError, ErrorKind},
    git::command::git_process_output,
    vcs::git_bridge::MAX_OPS,
};
use scope_git_process::ProcessLimits;
use std::{path::Path, process::Output, time::Duration};

pub(in crate::git) fn compared(
    repo: &Path,
    args: &[&str],
    (max_stdout, max_memory): (usize, u64),
    timeout: Duration,
    refusal: impl Fn() -> ApiError,
) -> Result<Output, ApiError> {
    let limits = ProcessLimits::new(timeout)
        .with_max_stdout_bytes(max_stdout)
        .with_max_memory_bytes(max_memory);
    git_process_output(git(repo).args(args), None, limits).map_err(|error| {
        if error.kind != ErrorKind::PayloadTooLarge {
            return error;
        }
        refusal()
    })
}

pub(in crate::git) fn too_many_files() -> ApiError {
    ApiError::payload_too_large(format!("one change can cover at most {MAX_OPS} files"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{
        command::{git_is_ancestor, init_bare},
        github_main::GitHubMainRepo,
        native_push::{
            MAX_OID_BYTES, bounded, commit_message, ensure_complete, keeps_tree, merge_base,
            read_files, succeeded, text,
        },
    };
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write as _;

    const LIMIT: Duration = Duration::from_secs(30);

    fn written(repo: &Path, args: &[&str], input: String) -> String {
        let input = (Some(input.into_bytes()), MAX_OID_BYTES);
        let output = succeeded(bounded(repo, args, input, LIMIT).unwrap()).unwrap();
        text(output).unwrap().trim().to_string()
    }

    fn named(repo: &Path, entry: &str, names: usize) -> String {
        let lines = (0..names).map(|name| format!("{entry}\t{name}\n"));
        let tree = written(repo, &["mktree"], lines.collect());
        format!("040000 tree {tree}")
    }

    fn blob(repo: &Path) -> String {
        let oid = written(repo, &["hash-object", "-w", "--stdin"], "x".to_string());
        format!("100644 blob {oid}")
    }

    fn oid(entry: &str) -> &str {
        entry.rsplit(' ').next().unwrap()
    }

    #[test]
    fn a_change_may_cover_exactly_the_most_files_and_no_more() {
        let folder = tempfile::tempdir().unwrap();
        let repo = folder.path();
        init_bare(repo, LIMIT).unwrap();
        let file = blob(repo);
        let allowed = named(repo, &named(repo, &file, 1_000), MAX_OPS / 1_000);
        let extra = format!("{allowed}\tshared\n{file}\tone-more\n");
        let refused = written(repo, &["mktree"], extra);
        let empty = written(repo, &["mktree"], String::new());
        let change = |old: Option<&str>, new: &str| {
            let change = read_files(repo, (old, new), String::new(), LIMIT);
            change
                .map(|change| change.ops.len())
                .map_err(|error| error.kind)
        };
        assert_eq!(change(None, oid(&allowed)), Ok(MAX_OPS));
        assert_eq!(change(Some(oid(&allowed)), &empty), Ok(MAX_OPS));
        assert_eq!(change(None, &refused), Err(ErrorKind::PayloadTooLarge));
        let removed = change(Some(&refused), &empty);
        assert_eq!(removed, Err(ErrorKind::PayloadTooLarge));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_comparison_stops_at_its_memory_limit() {
        const MEBIBYTE: u64 = 1024 * 1024;
        let folder = tempfile::tempdir().unwrap();
        let repo = folder.path();
        init_bare(repo, LIMIT).unwrap();
        let empty = written(repo, &["mktree"], String::new());
        let small = named(repo, &named(repo, &blob(repo), 1_000), 10);
        let large = named(repo, &small, 30);
        let compare = |tree: &str, max_memory: u64| {
            let args = ["diff-tree", "-r", &empty, oid(tree)];
            compared(repo, &args, (usize::MAX, max_memory), LIMIT, too_many_files)
                .map(|output| output.status.success())
                .map_err(|error| error.kind)
        };
        assert_eq!(compare(&small, 32 * MEBIBYTE), Ok(true));
        assert_eq!(compare(&large, 256 * MEBIBYTE), Ok(true));
        assert_eq!(
            compare(&large, 32 * MEBIBYTE),
            Err(ErrorKind::PayloadTooLarge)
        );
    }

    #[test]
    fn a_history_that_needs_too_much_memory_is_never_taken_for_an_answer() {
        let folder = tempfile::tempdir().unwrap();
        let repo = folder.path();
        init_bare(repo, LIMIT).unwrap();
        let who = "scope <scope@example.com> 1 +0000";
        let tree = written(repo, &["mktree"], String::new());
        let object = format!("tree {tree}\nauthor {who}\ncommitter {who}\n\nhello\n");
        let known = written(
            repo,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            object,
        );
        let mut large = ZlibEncoder::new(Vec::new(), Compression::fast());
        writeln!(large, "commit {}\0tree {tree}", 1_u64 << 47).unwrap();
        let shared = repo.join("objects").join("11");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("1".repeat(38)), large.finish().unwrap()).unwrap();
        let large = "1".repeat(40);
        let github = GitHubMainRepo {
            path: repo,
            timeout: LIMIT,
        };
        let refused = [
            git_is_ancestor(repo, &known, &large, "check").map(drop),
            merge_base(repo, &known, &large, LIMIT).map(drop),
            keeps_tree(repo, &known, (&known, &large), LIMIT).map(drop),
            ensure_complete(repo, &large, LIMIT),
            commit_message(repo, &large, LIMIT).map(drop),
            github.keeps(&large, Some(&known)).map(drop),
            github.commit(&large).map(drop),
        ];
        for refused in refused {
            assert_eq!(refused.unwrap_err().kind, ErrorKind::PayloadTooLarge);
        }
    }

    #[test]
    fn a_commit_message_is_read_without_looking_at_the_files() {
        let folder = tempfile::tempdir().unwrap();
        let repo = folder.path();
        init_bare(repo, LIMIT).unwrap();
        let missing = "1".repeat(40);
        let who = "scope <scope@example.com> 1 +0000";
        let commit = |parent: &str| {
            let object =
                format!("tree {missing}\n{parent}author {who}\ncommitter {who}\n\nhello\n");
            let args = [
                "hash-object",
                "-t",
                "commit",
                "-w",
                "--literally",
                "--stdin",
            ];
            written(repo, &args, object)
        };
        let root = commit("");
        let tip = commit(&format!("parent {root}\n"));
        assert_eq!(commit_message(repo, &tip, LIMIT).unwrap(), "hello");
    }
}
