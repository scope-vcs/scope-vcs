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
use axum::http::{HeaderMap, header::AUTHORIZATION};
use scope_domain::{
    repository::{VcsBackend, access::RepositoryAccess},
    requests::{Request, RequestBase},
    views::ViewId,
};
use scope_postgres::db::{GitReadSource, NativeAnchorScope, NativeAnchorTarget};
use scope_product_analytics::EventSource;
use scope_vcs::{DeltaOp, NativeRequestRevisionRequest, UploadedObject};

pub(crate) use super::{paths::MAX_OPS, write::MAX_MESSAGE_BYTES};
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
    let user = if headers.contains_key(AUTHORIZATION) {
        git_read_scope_user(state, headers).await
    } else {
        Err(ApiError::unauthorized("Git push credentials required"))
    };
    let user_id = user.as_ref().ok().map(|user| user.id.as_str());
    let Some(source) = state
        .metadata
        .repositories()
        .git_read_source(owner, repo_name, user_id)
        .await?
        .filter(|source| source.context.record.vcs_backend == VcsBackend::Native)
    else {
        return Ok(None);
    };
    let user = user?;
    let access = source.context.access.clone();
    let lifecycle_state = source.context.record.lifecycle_state;
    let repo =
        access::native_repo_for_source(state, source, view, (owner, repo_name, false)).await?;
    if !state.native_vcs_enabled {
        return Err(native_disabled(owner, repo_name));
    }
    let views = repo.repo_config.views();
    if !access::may_push_main(&access, lifecycle_state, views, view)
        && editable_requests(state, &repo, &access, &user.id)
            .await?
            .is_empty()
    {
        return Err(ApiError::forbidden(format!(
            "this account cannot push through the {} view",
            views.display_name(view)
        )));
    }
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
    (access, user_id): (&RepositoryAccess, Option<&str>),
    haves: Option<&[String]>,
) -> Result<ExportedRepo, ApiError> {
    let mut tips = Vec::new();
    if let Some(user_id) = user_id {
        let store = state.metadata.native_vcs();
        for request in editable_requests(state, repo, access, user_id).await? {
            let Some(change) = request.change.as_ref() else {
                continue;
            };
            let Some(revision) = store.latest_request_revision(&request.id).await? else {
                continue;
            };
            let author_id = request.author_user_id.clone().unwrap_or_default();
            match RequestTip::for_branch(&change.branch_name, author_id, revision) {
                Some(tip) => tips.push(tip),
                None => tracing::warn!(
                    request_id = %request.id,
                    "skipping a request whose branch is not a valid Git ref"
                ),
            }
        }
    }
    let target = NativeAnchorTarget {
        repo_id: &repo.repo_id,
        incarnation_id: &repo.incarnation_id,
        scope: NativeAnchorScope::View(repo.view.as_str()),
    };
    let config = || (repo.repo_config.clone(), &repo.view);
    let exported = git_export::export_anchored(state, target, config(), &tips, haves).await?;
    if !git_export::record_anchors(state, target, &exported).await? {
        return Ok(exported);
    }
    tracing::info!(view = %repo.view, "another export anchored this state first; re-exporting");
    let exported = git_export::export_anchored(state, target, config(), &tips, haves).await?;
    git_export::record_anchors(state, target, &exported).await?;
    Ok(exported)
}

pub(crate) async fn export_for_read(
    state: &AppState,
    reader: &NativeGitReader,
    haves: Option<&[String]>,
) -> Result<ExportedRepo, ApiError> {
    let viewer = (&reader.access, reader.viewer_user_id.as_deref());
    export_with_requests(state, &reader.repo, viewer, haves).await
}

pub(crate) async fn export_for_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    haves: Option<&[String]>,
) -> Result<ExportedRepo, ApiError> {
    let viewer = (&pusher.access, Some(pusher.user_id.as_str()));
    export_with_requests(state, &pusher.repo, viewer, haves).await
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
