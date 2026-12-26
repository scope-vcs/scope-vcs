use super::{GitRepo, changes::parse_nul_paths, git_output_in_repo};
use crate::error::CliError;
use anyhow::{Context, bail};
use scope_vcs::folders_beyond;
use std::{collections::BTreeSet, fs, path::PathBuf, process::Output};

pub(crate) fn git_worktree_directory(repo: &GitRepo) -> anyhow::Result<PathBuf> {
    let output = git_output_in_repo(repo, &["rev-parse", "--absolute-git-dir"])?;
    if !output.status.success() {
        bail!("inspect Git worktree directory failed");
    }
    Ok(PathBuf::from(String::from_utf8(output.stdout)?.trim()))
}

pub(crate) fn active_rebase_branch(repo: &GitRepo) -> anyhow::Result<Option<String>> {
    let directory = git_worktree_directory(repo)?;
    for name in ["rebase-merge", "rebase-apply"] {
        let state = directory.join(name);
        if state.exists() {
            let branch = fs::read_to_string(state.join("head-name"))?;
            return Ok(Some(
                branch
                    .trim()
                    .strip_prefix("refs/heads/")
                    .context("rebase does not belong to an attached branch")?
                    .to_string(),
            ));
        }
    }
    Ok(None)
}

pub(crate) fn rebase_original_head(repo: &GitRepo) -> anyhow::Result<Option<String>> {
    let directory = git_worktree_directory(repo)?;
    for name in ["rebase-merge", "rebase-apply"] {
        let state = directory.join(name);
        if state.exists() {
            return Ok(Some(
                fs::read_to_string(state.join("orig-head"))?
                    .trim()
                    .to_string(),
            ));
        }
    }
    Ok(None)
}

pub(crate) fn require_no_git_operation(repo: &GitRepo) -> anyhow::Result<()> {
    let directory = git_worktree_directory(repo)?;
    for name in [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "sequencer",
        "BISECT_LOG",
    ] {
        if directory.join(name).exists() {
            return Err(
                CliError::usage("finish the current Git operation before restacking").into(),
            );
        }
    }
    Ok(())
}

pub(crate) fn require_rebase_ready(
    repo: &GitRepo,
    branch: &str,
    new_base: &str,
    base: &str,
    head: &str,
) -> anyhow::Result<()> {
    require_no_git_operation(repo)?;
    let worktrees = git_output_in_repo(repo, &["worktree", "list", "--porcelain", "-z"])?;
    if !worktrees.status.success() {
        bail!("inspect Git worktrees failed");
    }
    let branch_ref = format!("branch refs/heads/{branch}");
    let owners = worktrees
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| *entry == branch_ref.as_bytes())
        .count();
    if owners != 1 {
        return Err(CliError::usage("the request branch must belong only to this worktree").into());
    }
    let range = format!("{base}..{head}");
    let merges = git_output_in_repo(repo, &["rev-list", "--merges", &range])?;
    if !merges.status.success() {
        bail!("inspect restack replay range failed");
    }
    if !merges.stdout.is_empty() {
        return Err(CliError::usage("the request layer contains merge commits; manually restack with preserved merge history, then publish an explicit base").into());
    }
    refuse_ignored_overwrites(repo, new_base, head, &range)
}

fn refuse_ignored_overwrites(
    repo: &GitRepo,
    new_base: &str,
    head: &str,
    range: &str,
) -> anyhow::Result<()> {
    let list = |args: &[&str]| {
        let output = git_output_in_repo(repo, args)?;
        if !output.status.success() {
            bail!("inspect files the restack would write failed");
        }
        parse_nul_paths(&output.stdout)
    };
    let names = ["-z", "--name-only", "--no-renames"];
    let changes = ["diff-tree", "-r", "--diff-filter=A"];
    let mut incoming = list(&[&changes[..], &names, &[head, new_base]].concat())?;
    let replayed = ["log", "--no-show-signature", "--format=", "--diff-filter=d"];
    incoming.extend(list(&[&replayed[..], &names, &[range]].concat())?);
    let in_the_way = incoming
        .iter()
        .filter_map(|path| {
            folders_beyond("", path)
                .find(|folder| {
                    fs::symlink_metadata(repo.join(folder)).is_ok_and(|found| !found.is_dir())
                })
                .or_else(|| {
                    fs::symlink_metadata(repo.join(path))
                        .is_ok()
                        .then_some(path)
                })
        })
        .collect::<BTreeSet<_>>();
    let ignored = [
        "--literal-pathspecs",
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "--",
    ];
    let mut lost = Vec::new();
    for paths in in_the_way.into_iter().collect::<Vec<_>>().chunks(500) {
        lost.extend(list(&[&ignored[..], paths].concat())?);
    }
    if lost.is_empty() {
        return Ok(());
    }
    Err(CliError::conflict(format!(
        "ignored local files would be overwritten in {}; move or remove them, then retry",
        lost.join(", ")
    ))
    .into())
}

pub(crate) fn rebase_layer(
    repo: &GitRepo,
    new_base: &str,
    old_base: &str,
    branch: &str,
) -> anyhow::Result<Output> {
    git_output_in_repo(
        repo,
        &[
            "-c",
            "rebase.autoStash=false",
            "-c",
            "rebase.updateRefs=false",
            "-c",
            "rebase.rebaseMerges=false",
            "rebase",
            "--no-autostash",
            "--no-update-refs",
            "--no-fork-point",
            "--onto",
            new_base,
            old_base,
            branch,
        ],
    )
}

pub(crate) fn resume_rebase(repo: &GitRepo, abort: bool) -> anyhow::Result<Output> {
    git_output_in_repo(
        repo,
        &[
            "-c",
            "core.editor=true",
            "-c",
            "rebase.autoStash=false",
            "-c",
            "rebase.updateRefs=false",
            "rebase",
            if abort { "--abort" } else { "--continue" },
        ],
    )
}
