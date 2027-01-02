mod import;

use super::{
    command::git_is_ancestor,
    native_push::{
        MAX_DIFF_MEMORY_BYTES, bounded, compared, read_files, succeeded, text, too_many_files,
    },
};
use crate::{
    error::{ApiError, ErrorKind},
    vcs::git_bridge::{GitPushChange, MAX_MESSAGE_BYTES},
};
use scope_domain::github::main_sync::{
    GITHUB_LFS_UNCHECKED_MESSAGE, GITHUB_MERGE_TOO_LARGE_MESSAGE,
};
use std::{collections::BTreeSet, path::Path, time::Duration};

const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;
const MAX_MERGE_MEMORY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) struct GitHubCommit {
    pub(crate) object: String,
    pub(crate) author: String,
    pub(crate) message: String,
}

pub(crate) struct TreeMerge {
    pub(crate) tree: String,
    pub(crate) conflicts: Vec<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct GitHubMainRepo<'a> {
    pub(crate) path: &'a Path,
    pub(crate) timeout: Duration,
}

impl GitHubMainRepo<'_> {
    fn read(&self, args: &[&str]) -> Result<Vec<u8>, ApiError> {
        succeeded(bounded(
            self.path,
            args,
            (None, MAX_LISTING_BYTES),
            self.timeout,
        )?)
    }

    fn resolve(&self, revision: &str) -> Result<String, ApiError> {
        let resolved = text(self.read(&["rev-parse", "--verify", revision])?)?;
        Ok(resolved.trim().to_string())
    }

    pub(crate) fn commit_oid(&self, revision: &str) -> Result<String, ApiError> {
        self.resolve(&format!("{revision}^{{commit}}"))
    }

    pub(crate) fn tree(&self, revision: &str) -> Result<String, ApiError> {
        self.resolve(&format!("{revision}^{{tree}}"))
    }

    pub(crate) fn contains(&self, descendant: &str, ancestor: &str) -> Result<bool, ApiError> {
        git_is_ancestor(self.path, ancestor, descendant, "compare GitHub main")
    }

    pub(crate) fn keeps(&self, tip: &str, commit: Option<&str>) -> Result<bool, ApiError> {
        let Some(commit) = commit else {
            return Ok(true);
        };
        let args = ["cat-file", "-e", commit];
        let known = bounded(self.path, &args, (None, MAX_LISTING_BYTES), self.timeout)?;
        Ok(known.status.success() && self.contains(tip, commit)?)
    }

    pub(crate) fn changed_paths(&self, old: &str, new: &str) -> Result<Vec<String>, ApiError> {
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            old,
            new,
        ];
        let limits = (MAX_LISTING_BYTES, MAX_DIFF_MEMORY_BYTES);
        let changed = compared(self.path, &args, limits, self.timeout, too_many_files)?;
        Ok(succeeded(changed)?
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect())
    }

    pub(crate) fn commit(&self, oid: &str) -> Result<Option<GitHubCommit>, ApiError> {
        let Ok(object) = String::from_utf8(self.read(&["cat-file", "commit", oid])?) else {
            return Ok(None);
        };
        let (headers, message) = object.split_once("\n\n").unwrap_or((object.as_str(), ""));
        let author = headers
            .lines()
            .find_map(|line| line.strip_prefix("author "))
            .and_then(|author| author.split_once(" <"))
            .map_or("", |(name, _)| name)
            .to_string();
        let message = match message.trim_end() {
            "" => "Commit from GitHub",
            message => &message[..message.floor_char_boundary(MAX_MESSAGE_BYTES)],
        }
        .to_string();
        Ok(Some(GitHubCommit {
            object,
            author,
            message,
        }))
    }

    pub(crate) fn merge_base(&self, left: &str, right: &str) -> Result<String, ApiError> {
        let base = text(self.read(&["merge-base", left, right])?)?;
        Ok(base.trim().to_string())
    }

    pub(crate) fn commits(&self, base: &str, tip: &str) -> Result<BTreeSet<String>, ApiError> {
        let listed = text(self.read(&["rev-list", &format!("{base}..{tip}")])?)?;
        Ok(listed.lines().map(str::to_string).collect())
    }

    pub(crate) fn first_parent_commits(
        &self,
        base: &str,
        tip: &str,
    ) -> Result<Vec<String>, ApiError> {
        let range = format!("{base}..{tip}");
        let listed = self.read(&[
            "rev-list",
            "--first-parent",
            "--reverse",
            "--parents",
            &range,
        ])?;
        let listed = text(listed)?;
        let starts_at_base = listed
            .lines()
            .next()
            .is_some_and(|line| line.split(' ').nth(1) == Some(base));
        if !starts_at_base {
            return Ok(vec![tip.to_string()]);
        }
        Ok(listed
            .lines()
            .filter_map(|line| line.split(' ').next())
            .map(str::to_string)
            .collect())
    }

    pub(crate) fn merge(&self, ours: &str, theirs: &str) -> Result<TreeMerge, ApiError> {
        self.merge_with("merge.renames=true", ours, theirs)
    }

    pub(crate) fn merge_by_path(&self, ours: &str, theirs: &str) -> Result<TreeMerge, ApiError> {
        self.merge_with("merge.renames=false", ours, theirs)
    }

    fn merge_with(&self, renames: &str, ours: &str, theirs: &str) -> Result<TreeMerge, ApiError> {
        let args = [
            "-c",
            renames,
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            ours,
            theirs,
        ];
        let limits = (MAX_LISTING_BYTES, MAX_MERGE_MEMORY_BYTES);
        let refusal = || ApiError::payload_too_large(GITHUB_MERGE_TOO_LARGE_MESSAGE);
        let output = compared(self.path, &args, limits, self.timeout, refusal)?;
        let merged = match output.status.code() {
            Some(0 | 1) => output.stdout,
            _ => succeeded(output)?,
        };
        let mut fields = merged
            .split(|byte| *byte == 0)
            .map(|field| String::from_utf8_lossy(field).into_owned())
            .filter(|field| !field.is_empty());
        let tree = fields
            .next()
            .ok_or_else(|| ApiError::internal_message("git merge-tree wrote no tree"))?;
        Ok(TreeMerge {
            tree,
            conflicts: fields.collect(),
        })
    }

    pub(crate) fn uses_lfs(&self, revision: &str, timeout: Duration) -> Result<bool, ApiError> {
        let args = [
            "grep",
            "--quiet",
            "--fixed-strings",
            "filter=lfs",
            revision,
            "--",
            ":(glob)**/.gitattributes",
        ];
        let output =
            bounded(self.path, &args, (None, MAX_LISTING_BYTES), timeout).map_err(|error| {
                if error.kind == ErrorKind::PayloadTooLarge {
                    return error;
                }
                ApiError::upstream_unavailable(
                    GITHUB_LFS_UNCHECKED_MESSAGE,
                    error.into_operator_diagnostic(),
                )
            })?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => succeeded(output).map(|_| false),
        }
    }

    pub(crate) fn change(
        &self,
        old: Option<&str>,
        new: &str,
        message: String,
    ) -> Result<GitPushChange, ApiError> {
        read_files(self.path, (old, new), message, self.timeout)
    }
}
