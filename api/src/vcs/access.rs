use crate::{error::ApiError, git::git_read_scope_user, state::AppState};
use axum::http::{HeaderMap, header::AUTHORIZATION};
use scope_domain::{
    repo_config::RepoConfig,
    repository::{RepoLifecycleState, access::MainPushMode},
    views::{ViewId, ZoneId},
};

pub(super) struct NativeRepo {
    pub(super) repo_id: String,
    pub(super) incarnation_id: String,
    pub(super) repo_config: RepoConfig,
    pub(super) view: ViewId,
    pub(super) zones: Vec<ZoneId>,
}

impl NativeRepo {
    fn new(
        repo_id: String,
        incarnation_id: String,
        repo_config: RepoConfig,
        view: &ViewId,
    ) -> Self {
        let zones = repo_config.views().view_zones(view).into_iter().collect();
        Self {
            repo_id,
            incarnation_id,
            repo_config,
            view: view.clone(),
            zones,
        }
    }

    pub(super) fn reads_zone(&self, zone: &ZoneId) -> bool {
        self.repo_config.views().reads_zone(&self.view, zone)
    }
}

pub(super) struct NativeWriter {
    pub(super) repo: NativeRepo,
    pub(super) author_id: String,
    may_push_main: bool,
    may_open_request: bool,
}

impl NativeWriter {
    pub(super) fn require(&self, kind: WriteKind) -> Result<(), ApiError> {
        let allowed = match kind {
            WriteKind::Main => self.may_push_main,
            WriteKind::Request => self.may_open_request,
            WriteKind::Prepare => self.may_push_main || self.may_open_request,
        };
        if allowed {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "this account cannot write through the {} view",
                self.repo.repo_config.views().display_name(&self.repo.view)
            )))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WriteKind {
    Prepare,
    Main,
    Request,
}

fn repo_not_found(owner: &str, repo_name: &str) -> ApiError {
    ApiError::not_found(format!("repo {owner}/{repo_name} not found"))
}

pub(super) async fn read_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeRepo, ApiError> {
    let viewer_user_id = if headers.contains_key(AUTHORIZATION) {
        Some(git_read_scope_user(state, headers).await?.id)
    } else {
        None
    };
    read_access_for_user(state, viewer_user_id.as_deref(), owner, repo_name, view).await
}

async fn read_access_for_user(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeRepo, ApiError> {
    let anonymous = viewer_user_id.is_none();
    let credentials_required = || ApiError::unauthorized("Scope credentials required");
    let Some(source) = state
        .metadata
        .repositories()
        .git_read_source(owner, repo_name, viewer_user_id)
        .await?
    else {
        return Err(if anonymous {
            credentials_required()
        } else {
            repo_not_found(owner, repo_name)
        });
    };
    let context = &source.context;
    let repository_readable = context.can_read(source.public_files_visible);
    match (repository_readable, context.can_read_view(view), anonymous) {
        (true, true, _) => Ok(NativeRepo::new(
            context.record.id.clone(),
            context.record.incarnation_id.clone(),
            source.repo_config,
            view,
        )),
        (_, _, true) => Err(credentials_required()),
        (false, _, false) => Err(repo_not_found(owner, repo_name)),
        (true, false, false) => Err(ApiError::not_found(format!(
            "view {view} of {owner}/{repo_name} not found"
        ))),
    }
}

pub(super) async fn write_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
    kind: WriteKind,
) -> Result<NativeWriter, ApiError> {
    let user = git_read_scope_user(state, headers).await?;
    let repo = read_access_for_user(state, Some(&user.id), owner, repo_name, view).await?;
    let context = state
        .metadata
        .repositories()
        .git_push_state(owner, repo_name, &user.id)
        .await?
        .filter(|context| context.repo_id == repo.repo_id)
        .ok_or_else(|| repo_not_found(owner, repo_name))?;
    let views = context.repo_config.views();
    let may_push_main = match context
        .access
        .main_push_mode(context.lifecycle_state, views)
    {
        MainPushMode::FirstPush | MainPushMode::Ready => views.is_full(view),
        MainPushMode::ThroughView(pusher_view) => &pusher_view == view,
        MainPushMode::Denied => false,
    };
    let may_open_request = context.lifecycle_state == RepoLifecycleState::Ready;
    let writer = NativeWriter {
        repo: NativeRepo::new(
            context.repo_id.clone(),
            repo.incarnation_id,
            context.repo_config.clone(),
            view,
        ),
        author_id: user.id,
        may_push_main,
        may_open_request,
    };
    writer.require(kind)?;
    Ok(writer)
}
