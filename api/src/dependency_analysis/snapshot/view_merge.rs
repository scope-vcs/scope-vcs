use super::{GIT_TIMEOUT, check_cancellation, deterministic_failure, git};
use scope_git_process::{ProcessCancellation, ProcessLimits, run_cancellable};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

const MAX_MERGE_TREE_OUTPUT_BYTES: usize = 64 * 1024;

pub(in crate::dependency_analysis) struct CombinedObjectRepo {
    _directory: TempDir,
    pub(in crate::dependency_analysis) path: PathBuf,
}

pub(in crate::dependency_analysis) fn combined_object_repo(
    scratch: &Path,
    object_sources: &[&Path],
    cancellation: &ProcessCancellation,
) -> anyhow::Result<CombinedObjectRepo> {
    check_cancellation(cancellation)?;
    fs::create_dir_all(scratch)?;
    let directory = tempfile::Builder::new()
        .prefix("objects-")
        .tempdir_in(scratch)?;
    let path = directory.path().join("repo.git");
    let path_text = path.to_string_lossy().into_owned();
    git(
        None,
        &["init", "--bare", "--template=", &path_text],
        None,
        64 * 1024,
        GIT_TIMEOUT,
        cancellation,
    )?;
    let alternates = object_sources
        .iter()
        .map(|source| {
            fs::canonicalize(source.join("objects"))
                .map(|objects| format!("{}\n", objects.display()))
        })
        .collect::<std::io::Result<String>>()?;
    fs::write(path.join("objects/info/alternates"), alternates)?;
    Ok(CombinedObjectRepo {
        _directory: directory,
        path,
    })
}

pub(in crate::dependency_analysis) fn merge_view_request_tree(
    repo: &Path,
    view_base_oid: &str,
    main_oid: &str,
    view_head_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<String> {
    check_cancellation(cancellation)?;
    let merge_base = format!("--merge-base={view_base_oid}");
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.hooksPath=/dev/null")
        .arg("--git-dir")
        .arg(repo)
        .args([
            "merge-tree",
            "--write-tree",
            &merge_base,
            main_oid,
            view_head_oid,
        ]);
    let output = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(GIT_TIMEOUT).with_max_stdout_bytes(MAX_MERGE_TREE_OUTPUT_BYTES),
        "merging a view request onto full main",
        cancellation,
    )?;
    match output.status.code() {
        Some(0) => {}
        Some(1) => {
            return Err(deterministic_failure(
                "view request conflicts with full main",
            ));
        }
        _ => anyhow::bail!(
            "merging a view request onto full main failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
    String::from_utf8(output.stdout)?
        .lines()
        .next()
        .map(str::trim)
        .filter(|tree| tree.len() == 40 && tree.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("merging a view request onto full main returned no tree"))
}
