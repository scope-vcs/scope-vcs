use super::{
    DEFAULT_SCOPE_BRANCH, announce_public_commit_metadata, ensure_intent_destination,
    ensure_push_intent_not_expired, main_push_denied, main_push_mode, push_head_with_intent,
    remote_view_mismatch,
};
use crate::{
    api::{
        ApiSession, CreatePushIntentParams, RequestListItemResponse, create_push_intent, get_repo,
        http_client, list_requests,
    },
    display::short_oid,
    error::CliError,
    execution::emit,
    git_repo::GitRepo,
    git_transport::ScopeRemote,
    login::session_from_cache_or_browser_with_progress,
    progress::PreparationProgress,
    repository_views::repository_views,
};
use scope_domain::{repository::access::MainPushMode, requests::main_push_request_attempt};
use serde_json::json;

pub(super) fn push(
    mut progress: PreparationProgress,
    git_repo: &GitRepo,
    api_url: &str,
    target: &ScopeRemote,
    head_oid: &str,
    no_review: bool,
) -> anyhow::Result<()> {
    progress.set_stage("Verifying login…")?;
    let client = http_client()?;
    let session = session_from_cache_or_browser_with_progress(&client, api_url, &progress)?;
    progress.set_stage("Loading repository access…")?;
    let api = session.api();
    let repo = get_repo(api, &target.owner, &target.repo)?;
    progress.cancellation().check()?;
    let views = repository_views(&repo)?;
    match main_push_mode(&repo.access, repo.lifecycle_state, &views) {
        MainPushMode::ThroughView(view) if view == target.view => {}
        MainPushMode::Ready | MainPushMode::FirstPush if views.is_full(&target.view) => {
            return super::push_to_main(progress, git_repo, api_url, target, head_oid, no_review);
        }
        MainPushMode::Denied | MainPushMode::FirstPush => {
            return Err(main_push_denied(target, repo.lifecycle_state));
        }
        MainPushMode::Ready => {
            return Err(remote_view_mismatch(target, &views, views.full()));
        }
        MainPushMode::ThroughView(view) => {
            return Err(remote_view_mismatch(target, &views, &view));
        }
    }
    progress.finish()?;
    if repo.vcs_backend == crate::api::VcsBackend::Native {
        let bearer = session.credentials.bearer();
        let main =
            super::native_main::refreshed_main(git_repo, target, bearer, repo.lifecycle_state)?;
        return super::native_main::push(git_repo, bearer, (target, main), head_oid);
    }
    let intent = create_push_intent(
        api,
        CreatePushIntentParams {
            owner: &target.owner,
            repo: &target.repo,
            head_oid,
            base_config_hash: None,
            config: None,
            view: &target.view,
        },
    )?;
    ensure_intent_destination(&intent, true)?;
    ensure_push_intent_not_expired(intent.expires_at_unix)?;
    let view_name = views.display_name(&target.view);
    if intent
        .base_head_oid
        .as_ref()
        .is_some_and(|view_main| view_main.as_str() == head_oid)
    {
        return emit(
            "push",
            &json!({
                "repository": format!("{}/{}", target.owner, target.repo),
                "remote": target.remote,
                "ref": format!("refs/heads/{DEFAULT_SCOPE_BRANCH}"),
                "commit": head_oid,
                "view": target.view,
                "landed": false,
                "request": null,
            }),
            vec![format!(
                "The {view_name} view's main is already at {}; nothing to push",
                short_oid(head_oid)
            )],
        );
    }
    eprintln!(
        "Publish {}/{} refs/heads/{DEFAULT_SCOPE_BRANCH} at commit {head_oid} through the {view_name} view",
        target.owner, target.repo
    );
    announce_public_commit_metadata(&views);
    push_head_with_intent(session.credentials.bearer(), target, head_oid, &intent)?;
    let request = landed_request(api, target, &session.user.id, head_oid)
        .map_err(|error| landed_without_receipt(target, head_oid, error))?;
    emit(
        "push",
        &json!({
            "repository": format!("{}/{}", target.owner, target.repo),
            "remote": target.remote,
            "ref": format!("refs/heads/{DEFAULT_SCOPE_BRANCH}"),
            "commit": head_oid,
            "view": target.view,
            "landed": true,
            "request": {"id": request.id, "handle": request.handle},
        }),
        vec![format!(
            "Landed as request {} ({}) in the {view_name} view",
            request.handle, request.id
        )],
    )
}

fn landed_request(
    api: ApiSession<'_>,
    target: &ScopeRemote,
    pusher_user_id: &str,
    head_oid: &str,
) -> anyhow::Result<RequestListItemResponse> {
    let mut newest: Option<(u64, RequestListItemResponse)> = None;
    let mut cursor = None;
    loop {
        let page = list_requests(api, &target.owner, &target.repo, cursor.as_deref())?;
        for request in page.requests {
            let Some(change) = &request.change else {
                continue;
            };
            let generated = main_push_request_attempt(&change.branch_name, head_oid);
            let Some(position) = generated.filter(|_| {
                request.author_user_id.as_deref() == Some(pusher_user_id)
                    && request.view.as_str() == target.view.as_str()
                    && change.head_oid.as_str() == head_oid
            }) else {
                continue;
            };
            if newest.as_ref().is_none_or(|(latest, _)| position > *latest) {
                newest = Some((position, request));
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    newest
        .map(|(_, request)| request)
        .ok_or_else(|| anyhow::anyhow!("Scope lists no main push request for {head_oid}"))
}

fn landed_without_receipt(
    target: &ScopeRemote,
    head_oid: &str,
    error: anyhow::Error,
) -> anyhow::Error {
    CliError::partial(
        format!(
            "the push to {}/{} landed as a request in the {} view, but Scope could not report which one: {error:#}",
            target.owner, target.repo, target.view
        ),
        json!({
            "repository": format!("{}/{}", target.owner, target.repo),
            "commit": head_oid,
            "view": target.view,
            "landed": true,
            "recovery": "Do not push again; inspect the existing main push request instead:",
            "recovery_commands": [["scope", "request", "list"]],
        }),
    )
    .into()
}
