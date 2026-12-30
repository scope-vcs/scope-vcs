mod remote_migration;

use crate::api::ApiSession;
use crate::auth::settled_cli_token;
use crate::display::short_oid;
use crate::{
    api::{EarlyReads, RepoSummaryResponse, api_url, get_repo, http_client, routes},
    git_repo::{
        EarlyListing, GitRepo, GitSnapshot, OpenBranch, ServerRefs, branch_config_value,
        clear_scope_push_address, current_branch, discover_git_repo,
        fetch_scope_refspecs_with_bearer, fetch_scope_remote_refs_with_bearer, git_repo_has_head,
        head_oid, install_scope_fetch_auth, open_branch, run_git_in_repo, scope_remote_is_set_up,
    },
    git_transport::ScopeRemote,
    login::session_from_cache_or_browser,
    push::DEFAULT_SCOPE_BRANCH,
    repo_config::{
        DIVERGED_VISIBILITY, WorktreeRepoConfigPresence, WorktreeRepoConfigSync,
        load_synced_worktree_scope_repo_config, sync_worktree_scope_repo_config,
        worktree_scope_repo_config_presence,
    },
    repository_views::{reader_repo_config, reads_full_view},
};
use crate::{error::CliError, execution::emit};
use anyhow::{Context, bail};
use serde_json::json;
use std::{collections::BTreeMap, process::Command};

pub fn run(explicit_remote: Option<&str>) -> anyhow::Result<()> {
    let api_url = api_url();
    let OpenBranch {
        repo,
        branch,
        head: previous_head,
    } = match open_branch() {
        Some(opened) => opened,
        None => open_branch_separately()?,
    };
    let api_url = api_url?;
    let snapshot = GitSnapshot::read_on(&repo, Some(branch.clone()))?;
    let configured =
        crate::context::select_scope_remote(&snapshot, &api_url, explicit_remote, None)?;
    let listing = settled_cli_token(&api_url)
        .and_then(|token| EarlyListing::ask(&repo, &configured.url(), &token));
    let remote = configured.remote.clone();
    let client = http_client(&api_url)?;
    let (owner, name) = (configured.owner.clone(), configured.repo.clone());
    let early = EarlyReads::ask(&client, &api_url, move |api| {
        vec![
            api.get(routes::repo(&owner, &name)),
            api.get(routes::repo_config(&owner, &name)),
        ]
    });
    let session = session_from_cache_or_browser(&client, &api_url)?.answering(early);
    let api = session.api();
    let summary = get_repo(api, &configured.owner, &configured.repo)?;
    let target = configured.at_origin_of(&summary.git_remote_url)?;
    let visibility_sync = sync_pull_visibility(&repo, api, &target, &summary)?;

    let result = (|| -> anyhow::Result<()> {
        remote_migration::move_other_remotes_to_git_origin(
            &repo,
            &snapshot,
            &configured,
            &target,
            &api_url,
        )?;
        if !scope_remote_is_set_up(&repo.root, &remote, &target.url(), &api_url).unwrap_or(false) {
            run_git_in_repo(&repo, &["remote", "set-url", &remote, &target.url()])?;
            install_scope_fetch_auth(&repo.root, &target.url(), &api_url)?;
            clear_scope_push_address(&repo.root, &remote)?;
        }
        let before = remote_refs(&repo, &remote)?;
        let listed = listing.and_then(|listing| listing.at(&target.url()));
        let view = target.view.as_str();
        let new = |has_new: &dyn Fn(&ServerRefs) -> bool| listed.as_ref().is_none_or(has_new);
        let bearer = session.credentials.bearer();
        if new(&|listed| listed.has_new_branches(&repo, &snapshot, &remote)) {
            fetch_scope_remote_refs_with_bearer(&repo, &target.url(), &remote, bearer)?;
        }
        if new(&|listed| listed.has_new_requests(&repo, &snapshot, (&remote, view))) {
            let refspec = format!("+refs/requests/*:refs/scope/requests/{remote}/{view}/*");
            fetch_scope_refspecs_with_bearer(&repo, &target.url(), &[refspec], bearer)?;
        }
        let after = remote_refs(&repo, &remote)?;
        let mut lines = ref_change_lines(&remote, &before, &after);
        if visibility_sync == WorktreeRepoConfigSync::Created {
            lines.push("Loaded this worktree's visibility config from Scope.".into());
        } else if visibility_sync == WorktreeRepoConfigSync::Refreshed {
            lines.push("Updated local visibility rules from Scope.".into());
        } else if visibility_sync == WorktreeRepoConfigSync::Diverged {
            lines.push(DIVERGED_VISIBILITY.into());
        } else if visibility_sync == WorktreeRepoConfigSync::BaseRecovered {
            lines.push("Recovered this worktree's visibility sync base.".into());
        }
        let upstream = tracked_branch(&repo, &remote, &branch)?;
        let tracked_name = upstream.as_deref().filter(|name| after.contains_key(*name));
        let mut head = None;
        if let Some(tracked_name) = tracked_name {
            let tracked = format!("refs/remotes/{remote}/{tracked_name}");
            eprintln!(
                "Fast-forward {}/{} local {branch} to {tracked} at {}",
                target.owner, target.repo, after[tracked_name]
            );
            run_git_in_repo(&repo, &["merge", "--ff-only", "--no-overwrite-ignore", &tracked]).map_err(|error| CliError::partial(
                format!("Fetched Scope refs, but could not fast-forward {branch}: {error:#}"),
                json!({"operation": "pull", "repository": format!("{}/{}", target.owner, target.repo), "fetched": true, "branch": branch, "previous_head": previous_head, "remote_refs": after, "visibility_setup": visibility_sync.as_str(), "recovery": "Inspect git status and the local branch divergence. Resolve local changes or divergence, then repeat scope pull; no force reset is needed."})
            ))?;
            head = Some(head_oid(&repo)?);
            lines.push(format!(
                "{branch} is up to date with {remote}/{tracked_name}."
            ));
        } else if let Some(upstream) = upstream {
            lines.push(format!("Fetched main and your requests; upstream {remote}/{upstream} for local branch {branch} is unavailable."));
        } else {
            lines.push(format!("Fetched main and your requests; local branch {branch} does not track a branch on {remote}, so it was not moved."));
        }

        let moved = head.as_ref().is_some_and(|head| *head != previous_head);
        let head = head.map_or_else(|| head_oid(&repo), Ok)?;
        emit(
            "pull",
            &json!({"repository": format!("{}/{}", target.owner, target.repo), "remote": remote, "branch": branch, "previous_head": previous_head, "head": head, "branch_moved": moved, "refs_before": before, "refs_after": after, "visibility_setup": visibility_sync.as_str()}),
            lines,
        )
    })();
    result.map_err(|error| {
        if matches!(
            visibility_sync,
            WorktreeRepoConfigSync::Unchanged | WorktreeRepoConfigSync::Diverged
        ) {
            error
        } else {
            visibility_setup_error(error, visibility_sync, &target, &remote, &branch)
        }
    })
}

fn open_branch_separately() -> anyhow::Result<OpenBranch> {
    let repo = discover_git_repo("scope pull")?;
    if !git_repo_has_head(&repo) {
        return Err(CliError::usage(
            "this checkout has no commits yet. To bring in Scope main, run git pull --update-shallow <remote> main",
        )
        .into());
    }
    let branch = current_branch(&repo)?;
    let head = head_oid(&repo)?;
    Ok(OpenBranch { repo, branch, head })
}

fn visibility_setup_error(
    error: anyhow::Error,
    visibility_sync: WorktreeRepoConfigSync,
    target: &ScopeRemote,
    remote: &str,
    branch: &str,
) -> anyhow::Error {
    let failure = crate::error::json_response(&error);
    let mut receipt = match failure.recovery {
        Some(serde_json::Value::Object(fields)) => serde_json::Value::Object(fields),
        Some(other) => json!({"previous_recovery": other}),
        None => {
            json!({"operation": "pull", "repository": format!("{}/{}", target.owner, target.repo), "remote": remote, "branch": branch, "recovery": "Local visibility state was saved. Fix the reported error, then rerun scope pull."})
        }
    };
    receipt["visibility_setup"] = json!(visibility_sync.as_str());
    CliError::with_recovery(failure.error, receipt).into()
}

fn sync_pull_visibility(
    repo: &GitRepo,
    api: ApiSession<'_>,
    target: &ScopeRemote,
    summary: &RepoSummaryResponse,
) -> anyhow::Result<WorktreeRepoConfigSync> {
    if !reads_full_view(summary)?
        && worktree_scope_repo_config_presence(&repo.root)? == WorktreeRepoConfigPresence::Complete
    {
        load_synced_worktree_scope_repo_config(&repo.root)?;
        return Ok(WorktreeRepoConfigSync::Unchanged);
    }
    let config = reader_repo_config(api, &target.owner, &target.repo, summary)?;
    sync_worktree_scope_repo_config(&repo.root, &config)
}

fn tracked_branch(repo: &GitRepo, remote: &str, branch: &str) -> anyhow::Result<Option<String>> {
    if branch_config_value(repo, branch, "remote")?.as_deref() != Some(remote) {
        return Ok(None);
    }
    Ok(branch_config_value(repo, branch, "merge")?
        .and_then(|reference| reference.strip_prefix("refs/heads/").map(str::to_owned)))
}

fn remote_refs(repo: &GitRepo, remote: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let prefix = format!("refs/remotes/{remote}");
    let output = Command::new("git")
        .current_dir(&repo.root)
        .args([
            "for-each-ref",
            "--format=%(refname:strip=3) %(objectname)",
            &prefix,
        ])
        .output()
        .context("inspect Scope remote refs")?;
    if !output.status.success() {
        bail!("inspect Scope remote refs failed");
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(name, _)| *name != "HEAD")
        .map(|(name, oid)| (name.to_string(), oid.to_string()))
        .collect())
}

fn ref_change_lines(
    remote: &str,
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut changed = false;
    for (name, oid) in after {
        match before.get(name) {
            None => {
                changed = true;
                let kind = if name == DEFAULT_SCOPE_BRANCH {
                    "branch"
                } else {
                    "request"
                };
                lines.push(format!("  [new {kind}] {name} -> {remote}/{name}"));
            }
            Some(previous) if previous != oid => {
                changed = true;
                lines.push(format!(
                    "  [updated] {name} {}..{}",
                    short_oid(previous),
                    short_oid(oid)
                ));
            }
            _ => {}
        }
    }
    for name in before.keys().filter(|name| !after.contains_key(*name)) {
        changed = true;
        lines.push(format!("  [removed] {remote}/{name}"));
    }
    if !changed {
        lines.push("No remote refs changed.".to_owned());
    }
    lines
}
