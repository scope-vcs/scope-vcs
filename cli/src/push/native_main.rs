use super::DEFAULT_SCOPE_BRANCH;
use crate::{
    api::{Bearer, RepoLifecycleState},
    error::CliError,
    execution::emit,
    git_repo::{
        GitRepo, StaleRefLease, fetch_scope_remote_with_bearer, is_ancestor,
        push_first_commit_with_bearer, push_head_to_ref_with_bearer, scope_remote_head_oid,
        tree_oid, try_run_git_in_repo,
    },
    git_transport::ScopeRemote,
};
use scope_domain::repo_config::{RepoConfig, repo_config_fingerprint};
use serde_json::json;
use std::path::Path;

fn config_edits_error(target: &ScopeRemote, config_path: &Path) -> anyhow::Error {
    CliError::conflict(format!(
        "{} has local edits. In {}/{}, run scope visibility preview, then scope visibility publish or scope visibility request --reason \"why access should change\". After approval, run scope pull, then retry scope push --main.",
        config_path.display(),
        target.owner,
        target.repo
    ))
    .into()
}

pub(super) fn reject_config_edits(
    target: &ScopeRemote,
    config: &RepoConfig,
    server_hash: &str,
    config_path: &Path,
) -> anyhow::Result<()> {
    if repo_config_fingerprint(config)? == server_hash {
        return Ok(());
    }
    Err(config_edits_error(target, config_path))
}

fn refresh_main(
    git_repo: &GitRepo,
    target: &ScopeRemote,
    bearer: Bearer<'_>,
) -> anyhow::Result<Option<String>> {
    fetch_scope_remote_with_bearer(
        git_repo,
        &target.url(),
        &target.remote,
        DEFAULT_SCOPE_BRANCH,
        bearer,
        None,
        "refresh Scope main failed; main was not changed",
    )?;
    scope_remote_head_oid(git_repo, &target.remote, DEFAULT_SCOPE_BRANCH)
}

fn align_head(git_repo: &GitRepo, pushed: &str, main: &str) -> anyhow::Result<bool> {
    if main == pushed || tree_oid(git_repo, main)? != tree_oid(git_repo, pushed)? {
        return Ok(false);
    }
    try_run_git_in_repo(
        git_repo,
        &[
            "update-ref",
            "-m",
            "scope push: adopt the commit Scope recorded",
            "HEAD",
            main,
            pushed,
        ],
    )
}

pub(super) fn refreshed_main(
    git_repo: &GitRepo,
    target: &ScopeRemote,
    bearer: Bearer<'_>,
    lifecycle_state: RepoLifecycleState,
) -> anyhow::Result<Option<String>> {
    if lifecycle_state == RepoLifecycleState::Ready {
        refresh_main(git_repo, target, bearer)
    } else {
        Ok(None)
    }
}

pub(super) fn push(
    git_repo: &GitRepo,
    bearer: Bearer<'_>,
    (target, main): (&ScopeRemote, Option<String>),
    head: &str,
) -> anyhow::Result<()> {
    if let Some(main) = &main
        && !is_ancestor(git_repo, main, head)?
    {
        return Err(CliError::conflict(
            "Scope main has commits this branch does not contain; run git pull --rebase, then rerun scope push --main",
        )
        .into());
    }
    eprintln!(
        "Publish {}/{} refs/heads/{DEFAULT_SCOPE_BRANCH} at commit {head}",
        target.owner, target.repo
    );
    let main_ref = format!("refs/heads/{DEFAULT_SCOPE_BRANCH}");
    let url = target.url();
    let pushed = match &main {
        Some(lease) => push_head_to_ref_with_bearer(&url, head, &main_ref, lease, bearer, &[]),
        None => push_first_commit_with_bearer(git_repo, &url, head, &main_ref, bearer),
    };
    if let Err(error) = pushed {
        if !error.is::<StaleRefLease>() {
            return Err(error);
        }
        if main.is_some() || refresh_main(git_repo, target, bearer)?.as_deref() != Some(head) {
            return Err(CliError::conflict(
                "Scope main moved during the push; rerun scope push --main",
            )
            .into());
        }
    }
    let recorded = refresh_main(git_repo, target, bearer)?.unwrap_or_else(|| head.to_string());
    let aligned = align_head(git_repo, head, &recorded)?;
    let mut lines = vec![format!(
        "Pushed to Scope: {}/{}\nPush applied by Scope.",
        target.owner, target.repo
    )];
    if aligned {
        lines.push(format!(
            "HEAD now points at the commit Scope recorded ({recorded}); the tree is unchanged."
        ));
    }
    emit(
        "push",
        &json!({"repository": format!("{}/{}", target.owner, target.repo), "remote": target.remote, "ref": main_ref, "commit": head, "recorded_commit": recorded, "head_aligned": aligned, "applied": true}),
        lines,
    )
}
