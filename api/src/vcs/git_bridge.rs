use super::{
    access::{self, NativeRepo},
    git_export::{self, RequestTip},
    objects::Uploads,
    requests, write,
};
use crate::{
    error::ApiError, git::git_read_scope_user, state::AppState,
    use_cases::git_receive::request_ref::request_actor_can_edit_ref,
};
use axum::http::HeaderMap;
use scope_domain::{
    repository::{access::RepositoryAccess, repo_id},
    requests::{Request, RequestBase},
    views::ViewId,
};
use scope_postgres::db::GitReadSource;
use scope_product_analytics::EventSource;
use scope_vcs::{DeltaOp, NativeRequestRevisionRequest, UploadedObject};

pub(crate) use git_export::{ExportedRepo, MAIN_GIT_REF, REQUEST_GIT_REF_PREFIX, ZoneSeqs};

const NATIVE_DISABLED: &str = "native Scope VCS is not enabled on this server";

pub(crate) fn native_disabled(owner: &str, repo_name: &str) -> ApiError {
    ApiError::upstream_unavailable(
        NATIVE_DISABLED,
        format!("{owner}/{repo_name} is on native Scope VCS but this server has it disabled"),
    )
}

pub(crate) struct NativeGitReader {
    repo: NativeRepo,
    access: RepositoryAccess,
    viewer_user_id: Option<String>,
}

impl NativeGitReader {
    pub(crate) fn new(
        source: GitReadSource,
        viewer_user_id: Option<String>,
        view: &ViewId,
    ) -> Self {
        let record = &source.context.record;
        Self {
            repo: NativeRepo::new(
                record.id.clone(),
                record.incarnation_id.clone(),
                source.repo_config,
                view,
            ),
            access: source.context.access,
            viewer_user_id,
        }
    }
}

pub(crate) struct NativeGitPusher {
    repo: NativeRepo,
    access: RepositoryAccess,
    user_id: String,
    owner: String,
    repo_name: String,
    event_source: EventSource,
}

impl NativeGitPusher {
    pub(crate) fn user_id(&self) -> &str {
        &self.user_id
    }
}

pub(crate) struct GitPushChange {
    pub(crate) ops: Vec<DeltaOp>,
    pub(crate) uploads: Vec<UploadedObject>,
    pub(crate) message: String,
}

pub(crate) async fn pusher(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<Option<NativeGitPusher>, ApiError> {
    let native = state.metadata.native_vcs();
    if !native.is_native(&repo_id(owner, repo_name)).await? {
        return Ok(None);
    }
    if !state.native_vcs_enabled {
        return Err(native_disabled(owner, repo_name));
    }
    let user = git_read_scope_user(state, headers).await?;
    let repo = access::read_access_for_user(state, Some(&user.id), owner, repo_name, view).await?;
    let access = state
        .metadata
        .repositories()
        .repository_access(owner, repo_name, Some(&user.id))
        .await?
        .filter(|context| context.record.incarnation_id == repo.incarnation_id)
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?
        .access;
    Ok(Some(NativeGitPusher {
        repo,
        access,
        user_id: user.id,
        owner: owner.to_string(),
        repo_name: repo_name.to_string(),
        event_source: crate::auth::scope::caller_event_source(headers),
    }))
}

async fn editable_requests(
    state: &AppState,
    repo: &NativeRepo,
    access: &RepositoryAccess,
    user_id: &str,
) -> Result<Vec<Request>, ApiError> {
    let candidates = state
        .metadata
        .requests()
        .branch_mutable_requests_with_invitee_status(&repo.repo_id, user_id)
        .await?;
    Ok(candidates
        .into_iter()
        .filter(|(request, is_invitee)| {
            request.view == repo.view
                && request_actor_can_edit_ref(
                    request,
                    user_id,
                    access.clone(),
                    *is_invitee,
                    repo.repo_config.views(),
                    &repo.view,
                )
        })
        .map(|(request, _)| request)
        .collect())
}

async fn export_with_requests(
    state: &AppState,
    repo: &NativeRepo,
    access: &RepositoryAccess,
    user_id: Option<&str>,
) -> Result<ExportedRepo, ApiError> {
    let mut tips = Vec::new();
    if let Some(user_id) = user_id {
        let store = state.metadata.native_vcs();
        for request in editable_requests(state, repo, access, user_id).await? {
            let Some(change) = request.change.as_ref() else {
                continue;
            };
            if let Some(revision) = store.latest_request_revision(&request.id).await? {
                tips.push(RequestTip {
                    branch: change.branch_name.clone(),
                    author_id: request.author_user_id.clone().unwrap_or_default(),
                    revision,
                });
            }
        }
    }
    git_export::export(state, repo, &tips).await
}

pub(crate) async fn export_for_read(
    state: &AppState,
    reader: &NativeGitReader,
) -> Result<ExportedRepo, ApiError> {
    let user_id = reader.viewer_user_id.as_deref();
    export_with_requests(state, &reader.repo, &reader.access, user_id).await
}

pub(crate) async fn export_for_push(
    state: &AppState,
    pusher: &NativeGitPusher,
) -> Result<ExportedRepo, ApiError> {
    export_with_requests(state, &pusher.repo, &pusher.access, Some(&pusher.user_id)).await
}

pub(crate) async fn push_main(
    state: &AppState,
    pusher: &NativeGitPusher,
    exported: &ExportedRepo,
    change: GitPushChange,
) -> Result<(), ApiError> {
    let writer = access::writer_for_user(
        state,
        pusher.user_id.clone(),
        &pusher.owner,
        &pusher.repo_name,
        &pusher.repo.view,
    )
    .await?;
    if writer.repo.policy_digest != pusher.repo.policy_digest {
        return Err(ApiError::conflict(
            "repository visibility policy changed during the push; fetch and push again",
        ));
    }
    let uploads = Uploads::verify(change.uploads)?;
    write::commit_git_push(
        state,
        &writer,
        change.message,
        (change.ops, uploads),
        &exported.zone_heads,
    )
    .await
    .map(drop)
}

pub(crate) async fn push_request(
    state: &AppState,
    pusher: &NativeGitPusher,
    branch: &str,
    base_zone_seqs: ZoneSeqs,
    change: GitPushChange,
) -> Result<(), ApiError> {
    let not_found = || {
        ApiError::not_found(format!(
            "no open request named {branch} accepts pushes from this account through this view"
        ))
    };
    let request = editable_requests(state, &pusher.repo, &pusher.access, &pusher.user_id)
        .await?
        .into_iter()
        .find(|request| {
            request
                .change
                .as_ref()
                .is_some_and(|change| change.branch_name == branch)
        })
        .ok_or_else(not_found)?;
    if matches!(request.change()?.base, RequestBase::Request { .. }) {
        return Err(ApiError::conflict(
            "stacked requests cannot be pushed over Git yet; push them with scope workspace push",
        ));
    }
    let author = access::request_author_for_user(
        state,
        pusher.user_id.clone(),
        (&pusher.owner, &pusher.repo_name, &pusher.repo.view),
        &request.id,
    )
    .await?;
    let body = NativeRequestRevisionRequest {
        base_zone_seqs,
        ops: change.ops,
        uploaded_objects: change.uploads,
        message: change.message,
        expected_incarnation_id: Some(pusher.repo.incarnation_id.clone()),
        expected_base_version: None,
        base_revision_id: None,
    };
    requests::upload_revision(state, author, body, pusher.event_source)
        .await
        .map(drop)
}
