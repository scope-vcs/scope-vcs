use crate::api::ApiSession;
use crate::display::short_oid;
use crate::{
    api::{RepoSummaryResponse, api_url, get_repo, http_client},
    git_repo::{
        GitRepo, GitSnapshot, branch_config_value, clear_scope_push_address, current_branch,
        ensure_git_repo_ready, fetch_scope_remote_refs_with_bearer, git_output_in_repo, head_oid,
        install_scope_fetch_auth, run_git_in_repo,
    },
    git_transport::ScopeRemote,
    login::session_from_cache_or_browser,
    push::DEFAULT_SCOPE_BRANCH,
    repo_config::{
        WorktreeRepoConfigPresence, WorktreeRepoConfigSync, load_synced_worktree_scope_repo_config,
        sync_missing_worktree_scope_repo_config, worktree_scope_repo_config_presence,
    },
    repository_views::reader_repo_config,
};
use crate::{error::CliError, execution::emit};
use anyhow::{Context, bail};
use serde_json::json;
use std::{collections::BTreeMap, process::Command};

pub fn run(explicit_remote: Option<&str>) -> anyhow::Result<()> {
    let repo = ensure_git_repo_ready("scope pull")?;
    let branch = current_branch(&repo)?;
    let previous_head = head_oid(&repo)?;
    let api_url = api_url()?;
    let snapshot = GitSnapshot::read(&repo)?;
    let configured =
        crate::context::select_scope_remote(&snapshot, &api_url, explicit_remote, false)?;
    let remote = configured.remote.clone();
    let client = http_client()?;
    let session = session_from_cache_or_browser(&client, &api_url)?;
    let api = ApiSession::new(&client, &api_url, &session.token);
    let summary = get_repo(api, &configured.owner, &configured.repo)?;
    let target = configured.at_origin_of(&summary.git_remote_url)?;
    let visibility_sync = sync_pull_visibility(&repo, api, &target, &summary)?;

    let result = (|| -> anyhow::Result<()> {
        move_other_remotes_to_git_origin(&repo, &snapshot, &configured, &target, &api_url)?;
        run_git_in_repo(&repo, &["remote", "set-url", &remote, &target.url()])?;
        install_scope_fetch_auth(&repo.root, &target.url(), &api_url)?;
        clear_scope_push_address(&repo.root, &remote)?;

        let before = remote_refs(&repo, &remote)?;
        fetch_scope_remote_refs_with_bearer(&repo, &target.url(), &remote, &session.token)?;
        let after = remote_refs(&repo, &remote)?;
        let mut lines = ref_change_lines(&remote, &before, &after);
        if visibility_sync == WorktreeRepoConfigSync::Created {
            lines.push("Loaded this worktree's visibility config from Scope.".into());
        } else if visibility_sync == WorktreeRepoConfigSync::BaseRecovered {
            lines.push("Recovered this worktree's visibility sync base.".into());
        }
        let upstream = tracked_branch(&repo, &remote, &branch)?;
        let tracked_name = upstream.as_deref().filter(|name| after.contains_key(*name));
        let mut moved = false;
        if let Some(tracked_name) = tracked_name {
            let tracked = format!("refs/remotes/{remote}/{tracked_name}");
            eprintln!(
                "Fast-forward {}/{} local {branch} to {tracked} at {}",
                target.owner, target.repo, after[tracked_name]
            );
            run_git_in_repo(&repo, &["merge", "--ff-only", &tracked]).map_err(|error| CliError::partial(
                format!("Fetched Scope refs, but could not fast-forward {branch}: {error:#}"),
                json!({"operation": "pull", "repository": format!("{}/{}", target.owner, target.repo), "fetched": true, "branch": branch, "previous_head": previous_head, "remote_refs": after, "visibility_setup": visibility_sync.as_str(), "recovery": "Inspect git status and the local branch divergence. Resolve local changes or divergence, then repeat scope pull; no force reset is needed."})
            ))?;
            moved = head_oid(&repo)? != previous_head;
            lines.push(format!(
                "{branch} is up to date with {remote}/{tracked_name}."
            ));
        } else if let Some(upstream) = upstream {
            lines.push(format!("Fetched main and your requests; upstream {remote}/{upstream} for local branch {branch} is unavailable."));
        } else {
            lines.push(format!("Fetched main and your requests; local branch {branch} does not track a branch on {remote}, so it was not moved."));
        }

        emit(
            "pull",
            &json!({"repository": format!("{}/{}", target.owner, target.repo), "remote": remote, "branch": branch, "previous_head": previous_head, "head": head_oid(&repo)?, "branch_moved": moved, "refs_before": before, "refs_after": after, "visibility_setup": visibility_sync.as_str()}),
            lines,
        )
    })();
    result.map_err(|error| {
        if visibility_sync == WorktreeRepoConfigSync::Unchanged {
            error
        } else {
            visibility_setup_error(error, visibility_sync, &target, &remote, &branch)
        }
    })
}

fn move_other_remotes_to_git_origin(
    repo: &GitRepo,
    snapshot: &GitSnapshot,
    configured: &ScopeRemote,
    target: &ScopeRemote,
    api_url: &str,
) -> anyhow::Result<()> {
    if configured.shares_origin_with(target) {
        return Ok(());
    }
    let moved = |url: &str| -> anyhow::Result<Option<String>> {
        match ScopeRemote::from_url(url) {
            Ok(other) if other.shares_origin_with(configured) => {
                Ok(Some(other.at_origin_of(&target.url())?.url()))
            }
            _ => Ok(None),
        }
    };
    for name in snapshot
        .remote_names()
        .filter(|name| *name != target.remote)
    {
        if let Ok(fetch) = snapshot.remote_fetch_url(name)
            && let Some(url) = moved(fetch)?
        {
            run_git_in_repo(repo, &["remote", "set-url", name, &url])?;
            install_scope_fetch_auth(&repo.root, &url, api_url)?;
        }
        let push_key = format!("remote.{name}.pushurl");
        let push_urls =
            git_output_in_repo(&repo.root, &["config", "--local", "--get-all", &push_key])?;
        for push in String::from_utf8_lossy(&push_urls.stdout).lines() {
            if let Some(url) = moved(push)? {
                run_git_in_repo(
                    repo,
                    &[
                        "config",
                        "--local",
                        "--fixed-value",
                        "--replace-all",
                        &push_key,
                        &url,
                        push,
                    ],
                )?;
                install_scope_fetch_auth(&repo.root, &url, api_url)?;
            }
        }
    }
    Ok(())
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
    if worktree_scope_repo_config_presence(&repo.root)? == WorktreeRepoConfigPresence::Complete {
        load_synced_worktree_scope_repo_config(&repo.root)?;
        return Ok(WorktreeRepoConfigSync::Unchanged);
    }
    let config = reader_repo_config(api, &target.owner, &target.repo, summary)?;
    sync_missing_worktree_scope_repo_config(&repo.root, &config)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo_config::default_scope_repo_config;
    use crate::test_support::TempDir;
    use std::fs;

    #[test]
    fn current_branch_must_track_the_selected_remote_before_merge() {
        let dir = TempDir::git_repo("pull-upstream", "main");
        dir.run_git(["config", "user.name", "Scope Test"]);
        dir.run_git(["config", "user.email", "scope@example.invalid"]);
        fs::write(dir.path().join("README.md"), "test\n").unwrap();
        dir.run_git(["add", "README.md"]);
        dir.run_git(["commit", "--quiet", "-m", "initial"]);
        dir.run_git([
            "remote",
            "add",
            "origin",
            "https://example.invalid/repo.git",
        ]);
        dir.run_git(["update-ref", "refs/remotes/origin/main", "HEAD"]);
        dir.run_git(["config", "branch.main.remote", "origin"]);
        dir.run_git(["config", "branch.main.merge", "refs/heads/main"]);
        let repo = GitRepo {
            root: dir.path().to_path_buf(),
        };

        assert_eq!(
            tracked_branch(&repo, "origin", "main").unwrap().as_deref(),
            Some("main")
        );
        assert_eq!(tracked_branch(&repo, "scope", "main").unwrap(), None);
        dir.run_git(["branch", "-m", "local-alias"]);
        assert_eq!(
            tracked_branch(&repo, "origin", "local-alias")
                .unwrap()
                .as_deref(),
            Some("main")
        );
    }

    #[test]
    fn linked_origin_tracking_stays_intact_while_visibility_is_initialized() {
        let main = TempDir::git_repo("pull-linked-main", "main");
        fs::write(main.path().join("README.md"), "initial\n").unwrap();
        main.run_git(["add", "README.md"]);
        main.run_git([
            "-c",
            "user.email=scope@example.test",
            "-c",
            "user.name=Scope Test",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ]);
        let linked = main.path().join("linked");
        main.run_git([
            "worktree",
            "add",
            "-b",
            "contribution",
            linked.to_str().unwrap(),
        ]);
        main.run_git([
            "remote",
            "add",
            "origin",
            "https://github.example/owner/repo",
        ]);
        main.run_git(["config", "branch.contribution.remote", "origin"]);
        main.run_git(["config", "branch.contribution.merge", "refs/heads/main"]);
        let repo = GitRepo { root: linked };
        let before = head_oid(&repo).unwrap();
        let config = default_scope_repo_config();

        assert_eq!(
            tracked_branch(&repo, "scope", "contribution").unwrap(),
            None
        );
        assert_eq!(
            sync_missing_worktree_scope_repo_config(&repo.root, &config).unwrap(),
            WorktreeRepoConfigSync::Created
        );
        assert_eq!(head_oid(&repo).unwrap(), before);
        assert_eq!(
            branch_config_value(&repo, "contribution", "remote")
                .unwrap()
                .as_deref(),
            Some("origin")
        );
    }

    #[test]
    fn visibility_receipt_preserves_fast_forward_recovery_and_conflict_category() {
        let target = ScopeRemote::parse(
            "https://scope.example",
            "scope",
            "https://scope.example/git/private/owner/repo",
        )
        .unwrap();
        let prior = json!({
            "operation": "pull",
            "fetched": true,
            "remote_refs": {"main": "abc123"},
            "recovery": "Resolve local divergence, then retry."
        });
        let error: anyhow::Error =
            CliError::partial("Could not fast-forward", prior.clone()).into();

        let wrapped = visibility_setup_error(
            error,
            WorktreeRepoConfigSync::Created,
            &target,
            "scope",
            "main",
        );
        let failure = crate::error::json_response(&wrapped);

        assert_eq!(crate::error::exit_code(&wrapped), 5);
        assert_eq!(failure.error.message, "Could not fast-forward");
        assert_eq!(
            failure.recovery.as_ref().unwrap()["fetched"],
            prior["fetched"]
        );
        assert_eq!(
            failure.recovery.as_ref().unwrap()["remote_refs"],
            prior["remote_refs"]
        );
        assert_eq!(
            failure.recovery.as_ref().unwrap()["recovery"],
            prior["recovery"]
        );
        assert_eq!(
            failure.recovery.as_ref().unwrap()["visibility_setup"],
            "created"
        );
    }
}
