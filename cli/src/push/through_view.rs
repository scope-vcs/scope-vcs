use super::{main_push_denied, main_push_mode, remote_view_mismatch};
use crate::{
    api::{get_repo, http_client},
    git_repo::GitRepo,
    git_transport::ScopeRemote,
    login::session_from_cache_or_browser_with_progress,
    progress::PreparationProgress,
    repository_views::repository_views,
};
use scope_domain::repository::access::MainPushMode;

pub(super) fn push(
    mut progress: PreparationProgress,
    git_repo: &GitRepo,
    api_url: &str,
    target: &ScopeRemote,
    head_oid: &str,
    no_review: bool,
) -> anyhow::Result<()> {
    progress.set_stage("Verifying login…")?;
    let client = http_client(api_url)?;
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
    let bearer = session.credentials.bearer();
    let main = super::native_main::refreshed_main(git_repo, target, bearer, repo.lifecycle_state)?;
    let max_bytes = repo.max_push_bytes;
    let pushed = (main.as_deref(), head_oid);
    super::refuse_unstorable_push(git_repo, max_bytes, pushed, super::SPLIT_PUSH)?;
    super::native_main::push(git_repo, bearer, (target, main), head_oid)
}
