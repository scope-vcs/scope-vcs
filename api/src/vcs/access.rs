use super::rebuild::ensure_current_policy;
use crate::{error::ApiError, git::git_read_scope_user, state::AppState};
use axum::http::{HeaderMap, header::AUTHORIZATION};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::{
        RepoLifecycleState, RepoRecord,
        access::{MainPushMode, RepositoryAccess, RepositoryActor},
    },
    requests::{Request, RequestViewer, request_policy},
    views::{ViewId, Views, ZoneId},
};
use scope_postgres::db::GitReadSource;
use scope_vcs::{WriteTarget, policy_digest};

#[derive(Clone)]
pub(crate) struct NativeRepo {
    pub(super) repo_id: String,
    pub(super) incarnation_id: String,
    pub(super) repo_config: RepoConfig,
    pub(super) view: ViewId,
    pub(super) zones: Vec<ZoneId>,
    pub(super) policy_digest: String,
}

impl NativeRepo {
    pub(super) fn new(
        repo_id: String,
        incarnation_id: String,
        repo_config: RepoConfig,
        view: &ViewId,
    ) -> Self {
        let zones = repo_config.views().view_zones(view).into_iter().collect();
        Self {
            repo_id,
            incarnation_id,
            policy_digest: policy_digest(&repo_config),
            repo_config,
            view: view.clone(),
            zones,
        }
    }

    pub(crate) fn from_record(record: &RepoRecord, repo_config: RepoConfig, view: &ViewId) -> Self {
        let (repo_id, incarnation_id) = (record.id.clone(), record.incarnation_id.clone());
        Self::new(repo_id, incarnation_id, repo_config, view)
    }

    pub(super) fn reads_zone(&self, zone: &ZoneId) -> bool {
        self.repo_config.views().reads_zone(&self.view, zone)
    }

    pub(super) fn shows(&self, zone: &ZoneId, path: &ScopePath) -> bool {
        self.repo_config.views().shows(&self.view, path, zone)
    }

    pub(super) fn is_full(&self) -> bool {
        self.repo_config.views().is_full(&self.view)
    }
}

pub(super) struct NativeRequestAuthor {
    pub(super) repo: NativeRepo,
    pub(super) author_id: String,
    pub(super) request: Request,
}

pub(super) struct NativeWriter {
    pub(super) repo: NativeRepo,
    pub(super) author_id: String,
    pub(super) main_target: WriteTarget,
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
    let viewer_user_id = viewer_user_id(state, headers).await?;
    read_access_for_user(state, viewer_user_id.as_deref(), owner, repo_name, view).await
}

pub(super) async fn viewer_user_id(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<String>, ApiError> {
    if !headers.contains_key(AUTHORIZATION) {
        return Ok(None);
    }
    Ok(Some(git_read_scope_user(state, headers).await?.id))
}

pub(super) async fn read_access_for_user(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeRepo, ApiError> {
    let anonymous = viewer_user_id.is_none();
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
    native_repo_for_source(state, source, view, (owner, repo_name, anonymous)).await
}

fn credentials_required() -> ApiError {
    ApiError::unauthorized("Scope credentials required")
}

pub(super) async fn native_repo_for_source(
    state: &AppState,
    source: GitReadSource,
    view: &ViewId,
    (owner, repo_name, anonymous): (&str, &str, bool),
) -> Result<NativeRepo, ApiError> {
    let public_files_visible = public_files_visible(state, &source).await?;
    let context = &source.context;
    let repository_readable = context.can_read(public_files_visible);
    match (repository_readable, context.can_read_view(view), anonymous) {
        (true, true, _) => Ok(NativeRepo::from_record(
            &context.record,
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

pub(super) async fn web_read_access(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    view: Option<ViewId>,
) -> Result<NativeRepo, ApiError> {
    let source = state
        .metadata
        .repositories()
        .git_read_source(owner, repo_name, viewer_user_id)
        .await?
        .ok_or_else(|| repo_not_found(owner, repo_name))?;
    let public_files_visible = public_files_visible(state, &source).await?;
    let context = &source.context;
    if !context.can_read(public_files_visible) {
        return Err(repo_not_found(owner, repo_name));
    }
    let view = match view {
        Some(view) => view,
        None => context.access.required_reader_view()?.clone(),
    };
    if !context.can_read_view(&view) {
        return Err(ApiError::forbidden("view access required"));
    }
    Ok(NativeRepo::from_record(
        &context.record,
        source.repo_config,
        &view,
    ))
}

async fn public_files_visible(state: &AppState, source: &GitReadSource) -> Result<bool, ApiError> {
    let context = &source.context;
    if context.access.actor != RepositoryActor::Public
        || context.record.lifecycle_state != RepoLifecycleState::Ready
    {
        return Ok(false);
    }
    let Some(anyone) = context.views.anyone() else {
        return Ok(false);
    };
    let repo = NativeRepo::from_record(&context.record, source.repo_config.clone(), anyone);
    ensure_current_policy(state, &repo).await?;
    Ok(state
        .metadata
        .native_vcs()
        .public_files_visible(&context.record.id, &source.repo_config)
        .await?)
}

pub(super) fn may_push_main(
    access: &RepositoryAccess,
    lifecycle_state: RepoLifecycleState,
    views: &Views,
    view: &ViewId,
) -> bool {
    match access.main_push_mode(lifecycle_state, views) {
        MainPushMode::FirstPush => views.is_full(view),
        MainPushMode::Ready => true,
        MainPushMode::ThroughView(pusher_view) => &pusher_view == view,
        MainPushMode::Denied => false,
    }
}

pub(super) async fn write_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeWriter, ApiError> {
    let user = git_read_scope_user(state, headers).await?;
    writer_for_user(state, user.id, owner, repo_name, view).await
}

pub(super) async fn writer_for_user(
    state: &AppState,
    user_id: String,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeWriter, ApiError> {
    let repo = read_access_for_user(state, Some(&user_id), owner, repo_name, view).await?;
    let context = state
        .metadata
        .repositories()
        .git_push_state(owner, repo_name, &user_id)
        .await?
        .filter(|context| {
            context.repo_id == repo.repo_id
                && context.incarnation.incarnation_id() == repo.incarnation_id
        })
        .ok_or_else(|| repo_not_found(owner, repo_name))?;
    let views = context.repo_config.views();
    if !may_push_main(&context.access, context.lifecycle_state, views, view) {
        return Err(ApiError::forbidden(format!(
            "this account cannot write through the {} view",
            views.display_name(view)
        )));
    }
    let push_mode = context
        .access
        .main_push_mode(context.lifecycle_state, views);
    let main_target = match (push_mode, context.access.actor) {
        (MainPushMode::FirstPush, _) => WriteTarget::FirstMain,
        (_, RepositoryActor::Owner) => WriteTarget::OwnerMain,
        _ => WriteTarget::Main,
    };
    Ok(NativeWriter {
        main_target,
        repo: NativeRepo::new(
            context.repo_id.clone(),
            repo.incarnation_id,
            context.repo_config.clone(),
            view,
        ),
        author_id: user_id,
    })
}

pub(super) async fn request_write_access(
    state: &AppState,
    headers: &HeaderMap,
    (owner, repo_name, view): (&str, &str, &ViewId),
    request_ref: &str,
) -> Result<NativeRequestAuthor, ApiError> {
    let user = git_read_scope_user(state, headers).await?;
    request_author_for_user(state, user.id, (owner, repo_name, view), request_ref).await
}

pub(super) async fn request_author_for_user(
    state: &AppState,
    user_id: String,
    (owner, repo_name, view): (&str, &str, &ViewId),
    request_ref: &str,
) -> Result<NativeRequestAuthor, ApiError> {
    let repo = read_access_for_user(state, Some(&user_id), owner, repo_name, view).await?;
    let context = state
        .metadata
        .repositories()
        .git_push_state(owner, repo_name, &user_id)
        .await?
        .filter(|context| {
            context.repo_id == repo.repo_id
                && context.incarnation.incarnation_id() == repo.incarnation_id
        })
        .ok_or_else(|| repo_not_found(owner, repo_name))?;
    let requests = state.metadata.requests();
    let request = match requests.request_by_id(request_ref).await? {
        Some(request) => Some(request),
        None => requests.request_by_name(&repo.repo_id, request_ref).await?,
    }
    .filter(|request| request.repo_id == repo.repo_id);
    let not_found = || ApiError::not_found("request not found");
    let request = request.ok_or_else(not_found)?;
    let is_invitee = requests.request_is_invitee(&request.id, &user_id).await?;
    if !request_actor_can_edit_ref(
        &request,
        &user_id,
        context.access.clone(),
        is_invitee,
        context.repo_config.views(),
        view,
    ) {
        return Err(not_found());
    }
    Ok(NativeRequestAuthor {
        repo: NativeRepo::new(
            repo.repo_id,
            repo.incarnation_id,
            context.repo_config.clone(),
            &request.view,
        ),
        author_id: user_id,
        request,
    })
}

pub(crate) fn request_actor_can_edit_ref(
    request: &Request,
    actor_user_id: &str,
    access: RepositoryAccess,
    is_invitee: bool,
    views: &Views,
    address_view: &ViewId,
) -> bool {
    views.may_read_view(address_view, &request.view)
        && request_policy(
            request,
            RequestViewer::new(access, Some(actor_user_id), is_invitee),
            views,
        )
        .branch_mutable
}
