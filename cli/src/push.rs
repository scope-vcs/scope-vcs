use crate::error::CliError;
use crate::{
    api::{RepoLifecycleState, RepositoryAccessResponse, api_url, get_repo_config, http_client},
    git_repo::{
        GitRepo, GitSnapshot, changed_paths_since_scope_base_at_commit, ensure_git_repo_ready,
        fetch_scope_remote_with_bearer, head_oid, scope_remote_head_oid,
        warn_if_dirty_working_tree,
    },
    git_transport::ScopeRemote,
    login::session_from_cache_or_browser_with_progress,
    progress::PreparationProgress,
    repo_config::{
        ensure_scope_repo_config_exists, load_worktree_scope_repo_config,
        load_worktree_scope_repo_config_base_hash, mark_worktree_scope_repo_config_synced,
        repo_config_path, write_worktree_scope_repo_config_with_base,
    },
    review::{ensure_review_terminal_available, run_push_review},
};
use scope_api_contract::{ErrorCode, ErrorResponse};
use scope_domain::{
    repo_config::repo_config_fingerprint,
    repository::access::{MainPushMode, RepositoryAccess},
    views::{ViewId, Views},
};

mod native_main;
mod through_view;

pub const DEFAULT_SCOPE_BRANCH: &str = "main";

pub fn run(explicit_remote: Option<&str>, no_review: bool) -> anyhow::Result<()> {
    let progress = PreparationProgress::start("Checking repository…")?;
    let git_repo = ensure_git_repo_ready("scope push")?;
    let reviewed_head_oid = head_oid(&git_repo)?;
    {
        let _pause = progress.pause();
        warn_if_dirty_working_tree(&git_repo)?;
    }
    let api_url = api_url()?;
    let views = crate::repo_config::worktree_views(&git_repo.root)?;
    let target = crate::context::select_scope_remote(
        &GitSnapshot::read(&git_repo)?,
        &api_url,
        explicit_remote,
        Some(&views),
    )?;
    if views.is_full(&target.view) {
        push_to_main(
            progress,
            &git_repo,
            &api_url,
            &target,
            &reviewed_head_oid,
            no_review,
        )
    } else {
        through_view::push(
            progress,
            &git_repo,
            &api_url,
            &target,
            &reviewed_head_oid,
            no_review,
        )
    }
}

pub(super) fn push_to_main(
    mut progress: PreparationProgress,
    git_repo: &GitRepo,
    api_url: &str,
    target: &ScopeRemote,
    reviewed_head_oid: &str,
    no_review: bool,
) -> anyhow::Result<()> {
    let remote = target.remote.as_str();
    let config_created = ensure_scope_repo_config_exists(&git_repo.root)?;
    let config_path = repo_config_path(&git_repo.root)?;
    let mut config = load_worktree_scope_repo_config(&git_repo.root)?;
    if !no_review {
        ensure_review_terminal_available("scope push review")?;
    }

    progress.set_stage("Verifying login…")?;
    let client = http_client()?;
    let session = session_from_cache_or_browser_with_progress(&client, api_url, &progress)?;
    progress.set_stage("Loading repository configuration…")?;
    let api = session.api();
    let push_context = get_repo_config(api, &target.owner, &target.repo)?;
    progress.cancellation().check()?;
    match main_push_mode(
        &push_context.access,
        push_context.lifecycle_state,
        push_context.config.views(),
    ) {
        MainPushMode::FirstPush | MainPushMode::Ready => {}
        MainPushMode::Denied => {
            return Err(main_push_denied(target, push_context.lifecycle_state));
        }
        MainPushMode::ThroughView(view) => {
            return Err(remote_view_mismatch(
                target,
                push_context.config.views(),
                &view,
            ));
        }
    }
    if config_created {
        write_worktree_scope_repo_config_with_base(&git_repo.root, &push_context.config)?;
        config = push_context.config.clone();
        let _pause = progress.pause();
        eprintln!("Created {}", config_path.display());
    } else {
        let local_config_hash = repo_config_fingerprint(&config)?;
        let base_hash = load_worktree_scope_repo_config_base_hash(&git_repo.root);
        if local_config_hash != push_context.config_hash
            && base_hash.as_ref().ok() != Some(&local_config_hash)
        {
            return Err(native_main::config_edits_error(target, &config_path));
        }
        match base_hash {
            Ok(hash) if hash == push_context.config_hash => {}
            Ok(_) | Err(_) if local_config_hash == push_context.config_hash => {
                mark_worktree_scope_repo_config_synced(&git_repo.root, &config)?;
            }
            Ok(hash) if hash == local_config_hash => {
                write_worktree_scope_repo_config_with_base(&git_repo.root, &push_context.config)?;
                config = push_context.config.clone();
                let _pause = progress.pause();
                eprintln!(
                    "Scope repo config changed; refreshed {}",
                    config_path.display()
                );
            }
            Ok(_) => return Err(CliError::conflict(format!(
                "Scope repo config changed, and local {} has unsynced edits. Run scope visibility edit, resolve the config, then retry scope push --main.", config_path.display()
            )).into()),
            Err(error) => return Err(CliError::conflict(format!(
                "{error}. Local {} has unsynced edits, so Scope will not overwrite it.", config_path.display()
            )).into()),
        }
    }
    if push_context.lifecycle_state == RepoLifecycleState::Ready {
        progress.set_stage("Refreshing Scope main…")?;
        fetch_scope_remote_with_bearer(
            git_repo,
            &target.url(),
            remote,
            DEFAULT_SCOPE_BRANCH,
            session.credentials.bearer(),
            Some(&progress.cancellation()),
            "refresh Scope main before push review failed; main was not changed",
        )?;
    }
    let scope_main = if push_context.lifecycle_state == RepoLifecycleState::Ready {
        scope_remote_head_oid(git_repo, remote, DEFAULT_SCOPE_BRANCH)?
    } else {
        None
    };
    progress.set_stage("Preparing review…")?;
    let reviewed_base_oid = if no_review {
        None
    } else if push_context.lifecycle_state == RepoLifecycleState::Ready {
        Some(scope_remote_head_oid(
            git_repo,
            remote,
            DEFAULT_SCOPE_BRANCH,
        )?)
    } else {
        Some(None)
    };
    if let Some(review_base_oid) = &reviewed_base_oid {
        let changed_paths = changed_paths_since_scope_base_at_commit(
            git_repo,
            review_base_oid.as_deref(),
            reviewed_head_oid,
        )?;
        config = run_push_review(git_repo, reviewed_head_oid, &changed_paths, &mut progress)?;
    } else {
        progress.finish()?;
    }
    native_main::reject_config_edits(target, &config, &push_context.config_hash, &config_path)?;
    let bearer = session.credentials.bearer();
    native_main::push(git_repo, bearer, (target, scope_main), reviewed_head_oid)
}

fn main_push_mode(
    access: &RepositoryAccessResponse,
    lifecycle_state: RepoLifecycleState,
    views: &Views,
) -> MainPushMode {
    RepositoryAccess {
        actor: access.actor.into(),
        view: access.view.clone().map(Into::into),
        can_push: access.can_push,
        can_change_file_visibility: access.can_change_file_visibility,
        can_manage_members: access.can_manage_members,
        can_delete_repo: access.can_delete_repo,
    }
    .main_push_mode(lifecycle_state.into(), views)
}

pub(crate) fn pushes_main_through(
    access: &RepositoryAccessResponse,
    lifecycle_state: RepoLifecycleState,
    views: &Views,
    remote_view: &ViewId,
) -> bool {
    match main_push_mode(access, lifecycle_state, views) {
        MainPushMode::FirstPush | MainPushMode::Ready => remote_view == views.full(),
        MainPushMode::ThroughView(view) => &view == remote_view,
        MainPushMode::Denied => false,
    }
}

fn main_push_denied(target: &ScopeRemote, lifecycle_state: RepoLifecycleState) -> anyhow::Error {
    let permission = if lifecycle_state == RepoLifecycleState::AwaitingFirstPush {
        "owner access to first-push"
    } else {
        "write access to"
    };
    CliError::new(ErrorResponse::new(
        ErrorCode::Forbidden,
        format!(
            "you do not have {permission} {}/{}",
            target.owner, target.repo
        ),
    ))
    .into()
}

fn remote_view_mismatch(target: &ScopeRemote, views: &Views, push_view: &ViewId) -> anyhow::Error {
    CliError::usage(format!(
        "your pushes to main go through the {} view, but remote {} reads the {} view; push from a remote on {}",
        views.display_name(push_view),
        target.remote,
        views.display_name(&target.view),
        target.url_for_view(push_view)
    ))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn main_pushes_go_through_the_full_view_or_the_pushers_own_view() {
        let views: Views = serde_json::from_value(json!({
            "zones": ["public", "private", "agent"],
            "views": [
                {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
                {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
                {"id": "agent", "name": "Agent", "zones": ["agent", "public"], "readers": "assigned"},
            ],
        }))
        .unwrap();
        let access = |view: &str, can_push| RepositoryAccessResponse {
            actor: crate::api::RepositoryActor::Member,
            view: Some(ViewId::parse(view).unwrap().into()),
            can_push,
            can_change_file_visibility: false,
            can_manage_members: false,
            can_delete_repo: false,
        };
        let pushes = |access: &RepositoryAccessResponse, remote: &str| {
            pushes_main_through(
                access,
                RepoLifecycleState::Ready,
                &views,
                &ViewId::parse(remote).unwrap(),
            )
        };

        assert!(pushes(&access("private", true), "private"));
        assert!(!pushes(&access("private", true), "agent"));
        assert!(pushes(&access("agent", true), "agent"));
        assert!(!pushes(&access("agent", true), "public"));
        assert!(!pushes(&access("agent", true), "private"));
        assert!(!pushes(&access("agent", false), "agent"));
    }
}
