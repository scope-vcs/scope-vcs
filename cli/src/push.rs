use crate::unix_now;
use crate::{
    api::{
        CreatePushIntentParams, CreatePushIntentResponse, RepoLifecycleState,
        RepositoryAccessResponse, VcsBackend, api_url, create_push_intent, get_repo_config,
        http_client,
    },
    git_repo::{
        GitRepo, GitSnapshot, changed_paths_since_scope_base_at_commit, ensure_git_repo_ready,
        fetch_scope_remote_with_bearer, head_oid, mark_scope_remote_pushed, push_head_with_bearer,
        scope_remote_head_oid, warn_if_dirty_working_tree,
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
use crate::{
    error::{CliError, GitRetrySafety},
    execution::emit,
};
use scope_api_contract::{ErrorCode, ErrorResponse};
use scope_domain::{
    repo_config::repo_config_fingerprint,
    repository::access::{MainPushMode, RepositoryAccess},
    views::{ViewId, Views},
};
use serde_json::json;

mod native_main;
mod through_view;

pub const DEFAULT_SCOPE_BRANCH: &str = "main";
const PUBLIC_COMMIT_METADATA_NOTICE: &str =
    "Commits that touch only public files keep their messages and authors in the public view.";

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
        if push_context.vcs_backend == VcsBackend::Native
            && local_config_hash != push_context.config_hash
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
    let native = push_context.vcs_backend == VcsBackend::Native;
    let local_remote_head = scope_remote_head_oid(git_repo, remote, DEFAULT_SCOPE_BRANCH)?;
    if push_context.lifecycle_state == RepoLifecycleState::Ready
        && (native || local_remote_head.as_deref() != push_context.head_oid.as_deref())
    {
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
    let scope_main = if native && push_context.lifecycle_state == RepoLifecycleState::Ready {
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
    if native {
        native_main::reject_config_edits(target, &config, &push_context.config_hash, &config_path)?;
        let bearer = session.credentials.bearer();
        return native_main::push(git_repo, bearer, (target, scope_main), reviewed_head_oid);
    }
    let base_config_hash = load_worktree_scope_repo_config_base_hash(&git_repo.root)?;
    let intent = create_push_intent(
        api,
        CreatePushIntentParams {
            owner: &target.owner,
            repo: &target.repo,
            head_oid: reviewed_head_oid,
            base_config_hash: Some(&base_config_hash),
            config: Some(&config),
            view: &target.view,
        },
    )?;
    ensure_intent_destination(&intent, false)?;
    if let Some(review_base_oid) = &reviewed_base_oid {
        ensure_reviewed_base_matches_intent(
            review_base_oid.as_deref(),
            intent.base_head_oid.as_deref(),
        )?;
    }
    ensure_review_base_matches_intent(
        git_repo,
        &target.url(),
        remote,
        session.credentials.bearer(),
        intent.base_head_oid.as_deref(),
    )?;
    ensure_push_intent_not_expired(intent.expires_at_unix)?;
    eprintln!(
        "Publish {}/{} refs/heads/{} at commit {}",
        target.owner, target.repo, DEFAULT_SCOPE_BRANCH, reviewed_head_oid
    );
    announce_public_commit_metadata(config.views());

    push_head_with_intent(
        session.credentials.bearer(),
        target,
        reviewed_head_oid,
        &intent,
    )?;
    let mut receipt = json!({"repository": format!("{}/{}", target.owner, target.repo), "remote": remote, "ref": format!("refs/heads/{DEFAULT_SCOPE_BRANCH}"), "commit": reviewed_head_oid, "applied": true, "tracking_updated": false, "config_synced": false});
    mark_scope_remote_pushed(git_repo, remote, DEFAULT_SCOPE_BRANCH, reviewed_head_oid)
        .map_err(|error| applied_push_error(&receipt, format!("Push applied, but local tracking setup failed: {error:#}"), "Keep this commit. Fix the reported local Git error, then run scope pull before publishing again."))?;
    receipt["tracking_updated"] = json!(true);
    mark_worktree_scope_repo_config_synced(&git_repo.root, &config)
        .map_err(|error| applied_push_error(&receipt, format!("Push applied, but saving local visibility configuration failed: {error:#}"), "Keep this commit. Fix the reported local filesystem error, then run scope visibility show before publishing again."))?;
    receipt["config_synced"] = json!(true);
    emit(
        "push",
        &receipt,
        vec![format!(
            "Pushed to Scope: {}/{}\nPush applied by Scope.",
            target.owner, target.repo
        )],
    )
}

fn announce_public_commit_metadata(views: &Views) {
    if views.anyone().is_some() {
        eprintln!("{PUBLIC_COMMIT_METADATA_NOTICE}");
    }
}

fn applied_push_error(receipt: &serde_json::Value, message: String, recovery: &str) -> CliError {
    let mut receipt = receipt.clone();
    receipt["operation"] = json!("push");
    receipt["recovery"] = json!(recovery);
    CliError::partial(message, receipt)
}

fn ensure_push_intent_not_expired(expires_at_unix: u64) -> anyhow::Result<()> {
    if push_intent_expired(expires_at_unix) {
        return Err(
            CliError::conflict("Scope push review expired; rerun scope push --main").into(),
        );
    }
    Ok(())
}

fn push_intent_expired(expires_at_unix: u64) -> bool {
    unix_now() >= expires_at_unix
}

fn ensure_review_base_matches_intent(
    git_repo: &GitRepo,
    push_url: &str,
    remote: &str,
    bearer: crate::api::Bearer<'_>,
    intent_base_head_oid: Option<&str>,
) -> anyhow::Result<()> {
    let Some(intent_base_head_oid) = intent_base_head_oid else {
        return Ok(());
    };
    if scope_remote_head_oid(git_repo, remote, DEFAULT_SCOPE_BRANCH)?.as_deref()
        == Some(intent_base_head_oid)
    {
        return Ok(());
    }

    fetch_scope_remote_with_bearer(
        git_repo,
        push_url,
        remote,
        DEFAULT_SCOPE_BRANCH,
        bearer,
        None,
        "refresh Scope main before push review failed; main was not changed",
    )?;
    if scope_remote_head_oid(git_repo, remote, DEFAULT_SCOPE_BRANCH)?.as_deref()
        == Some(intent_base_head_oid)
    {
        return Ok(());
    }
    Err(
        CliError::conflict("Scope changed while preparing push review; rerun scope push --main")
            .into(),
    )
}

fn ensure_reviewed_base_matches_intent(
    reviewed_base_oid: Option<&str>,
    intent_base_head_oid: Option<&str>,
) -> anyhow::Result<()> {
    if reviewed_base_oid != intent_base_head_oid {
        return Err(CliError::conflict(
            "Scope changed while preparing push review; rerun scope push --main",
        )
        .into());
    }
    Ok(())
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

fn ensure_intent_destination(
    intent: &CreatePushIntentResponse,
    lands_as_request: bool,
) -> anyhow::Result<()> {
    if intent.lands_as_request == lands_as_request {
        return Ok(());
    }
    Err(CliError::conflict(
        "your repository access changed while preparing the push; rerun scope push --main",
    )
    .into())
}

fn push_head_with_intent(
    bearer: crate::api::Bearer<'_>,
    target: &ScopeRemote,
    head_oid: &str,
    intent: &CreatePushIntentResponse,
) -> anyhow::Result<()> {
    match push_head_with_bearer(
        &target.url(),
        head_oid,
        DEFAULT_SCOPE_BRANCH,
        bearer,
        &intent.token,
        if intent.lands_as_request {
            GitRetrySafety::MayCreateRequest
        } else {
            GitRetrySafety::Idempotent
        },
    ) {
        Err(_) if push_intent_expired(intent.expires_at_unix) => {
            Err(CliError::conflict("Scope push review expired; rerun scope push --main").into())
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_push_intent_reports_rerun_message() {
        let error = ensure_push_intent_not_expired(0).unwrap_err();
        assert_eq!(crate::error::exit_code(&error), 5);
        assert!(
            error
                .to_string()
                .contains("Scope push review expired; rerun scope push --main")
        );
        ensure_push_intent_not_expired(unix_now().saturating_add(60)).unwrap();
    }

    #[test]
    fn reviewed_base_must_match_push_intent_base() {
        ensure_reviewed_base_matches_intent(None, None).unwrap();
        ensure_reviewed_base_matches_intent(Some("abc"), Some("abc")).unwrap();
        let error = ensure_reviewed_base_matches_intent(Some("abc"), Some("def")).unwrap_err();
        assert_eq!(crate::error::exit_code(&error), 5);
        assert!(
            error
                .to_string()
                .contains("Scope changed while preparing push review; rerun scope push --main")
        );
        assert!(ensure_reviewed_base_matches_intent(None, Some("def")).is_err());
        assert!(ensure_reviewed_base_matches_intent(Some("abc"), None).is_err());
    }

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

    #[test]
    fn a_push_intent_must_land_where_the_remote_view_says() {
        let intent = |lands_as_request| CreatePushIntentResponse {
            token: "intent".into(),
            base_head_oid: None,
            expires_at_unix: 0,
            lands_as_request,
        };
        ensure_intent_destination(&intent(true), true).unwrap();
        ensure_intent_destination(&intent(false), false).unwrap();
        let error = ensure_intent_destination(&intent(true), false).unwrap_err();
        assert_eq!(crate::error::exit_code(&error), 5);
        assert!(
            error
                .to_string()
                .contains("your repository access changed while preparing the push")
        );
    }
}
