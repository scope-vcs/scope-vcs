use crate::{
    error::ApiError,
    git::{
        cache::GitRepoHandle,
        command::git_command_output,
        pool_install::{pack_count, write_shelf},
    },
};
use std::process::Command;

const MAX_POOL_REPO_PACKS: usize = 16;

pub(super) async fn consolidate_pool_repos(repository_id: &str, repos: Vec<GitRepoHandle>) {
    for repo in repos {
        let path = repo.to_path_buf();
        if let Err(error) = write_shelf(&path, move || consolidate_pool_packs(&repo)).await {
            tracing::warn!(
                repository_id,
                error = %error.operator_diagnostic(),
                "request object packs were not consolidated"
            );
        }
    }
}

fn consolidate_pool_packs(objects_repo: &GitRepoHandle) -> Result<(), ApiError> {
    if pack_count(objects_repo) <= MAX_POOL_REPO_PACKS {
        return Ok(());
    }
    git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(objects_repo.as_ref())
            .args([
                "repack",
                "--geometric=2",
                "--local",
                "-d",
                "--no-write-bitmap-index",
                "--write-midx",
                "-q",
            ]),
        None,
    )
    .map(drop)
}
