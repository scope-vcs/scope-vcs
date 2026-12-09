use crate::after_commit::AfterCommit;
use crate::{
    auth::{
        scope::{caller_event_source, optional_scope_user, require_scope_user},
        tokens::{generate_first_push_token, generate_git_push_token},
        viewer::Viewer,
    },
    error::ApiError,
    http::repo_versions::{RepoVersion, RepoVersionRead, repo_version_file, repo_version_files},
    http::responses::*,
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::{
    CreateRepoRequest, CreateRepoResponse, OwnerProfileResponse, RepoConfigResponse,
    RepoSummaryResponse,
};
use scope_domain::policy::ScopePath;
use scope_domain::repository::{VcsBackend, access::RepositoryActor};
use scope_domain::views::ViewId;
use scope_postgres::db::RepoSummaryRead;
use scope_product_analytics::ProductEvent;

pub(crate) async fn get_owner_repositories(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    viewer: Viewer,
) -> Result<Json<OwnerProfileResponse>, ApiError> {
    let profile = state
        .metadata
        .repositories()
        .owner_profile(&handle, viewer.user_id())
        .await?
        .ok_or_else(|| ApiError::not_found(format!("user {handle} not found")))?;
    let mut repositories = Vec::new();
    for summary in profile.repositories {
        repositories.push(repo_summary_response(&state, summary));
    }
    repositories.sort_by(|left, right| left.id.cmp(&right.id));

    Ok(Json(OwnerProfileResponse {
        handle: profile.handle,
        repositories,
    }))
}

pub(crate) async fn create_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CreateRepoRequest>,
) -> Result<Json<CreateRepoResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    if input
        .vcs_backend
        .is_some_and(|backend| VcsBackend::from(backend) != VcsBackend::Native)
    {
        return Err(ApiError::bad_request(
            "new repositories use native Scope VCS; the legacy Git backend is retired",
        ));
    }
    let default_zone = input.file_default_zone.map(Into::into).unwrap_or_else(|| {
        scope_domain::views::Views::builtin()
            .full_only_zone()
            .clone()
    });
    let git_origin: &str = &state.git_public_url;
    let (secret, token) = generate_first_push_token(&user.id)?;
    let (push_secret, push_token) = generate_git_push_token(&user.id)?;
    let now = unix_now()?;

    let repo = state
        .metadata
        .repositories()
        .create_repo_with_init_tokens(
            scope_postgres::db::CreateRepositoryCommand {
                owner_user_id: user.id.clone(),
                name: input.name.clone(),
                default_zone,
                vcs_backend: VcsBackend::Native,
                init_tokens: (token, push_token),
                now_unix: now,
            },
            |_| Ok::<_, ApiError>(()),
        )
        .await?;

    let summary = repo_summary_for_access(
        &repo.record,
        repo.access_for_user_id(&user.id),
        repo.repo_config.views(),
        0,
        git_origin,
    )
    .ok_or_else(|| ApiError::internal_message("created repository is missing owner role"))?;
    let init = repo_init_response(&repo, summary.clone(), now, secret, push_secret);

    let created = CreateRepoResponse {
        repo: summary,
        init,
    };

    Ok(Json(created))
}

pub(crate) async fn get_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<RepoSummaryResponse>, ApiError> {
    let user = optional_scope_user(&state, &headers).await?;
    let summary = state
        .metadata
        .repositories()
        .repo_summary(
            &owner,
            &repo_name,
            user.as_ref().map(|user| user.id.as_str()),
        )
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;

    Ok(Json(repo_summary_response(&state, summary)))
}

pub(crate) async fn delete_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<DeleteRepoResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let repo = state
        .metadata
        .repositories()
        .repository_access(&owner, &repo_name, None)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;
    let incarnation = repo.incarnation();
    let delete_version = repo.record.change_version.saturating_add(1);
    let repo_id = state
        .metadata
        .repositories()
        .delete_repo(&owner, &repo_name, &incarnation, &user.id, unix_now()?)
        .await?;
    state.after_commit([
        AfterCommit::repo_change(&incarnation, delete_version, RepoChangeReason::RepoDeleted),
        AfterCommit::Analytics(
            ProductEvent::repository_deleted(&user.id, incarnation.incarnation_id())
                .with_source(caller_event_source(&headers)),
        ),
    ]);

    crate::use_cases::content_cleanup::best_effort_drain_pending_repo_storage_deletions(&state)
        .await;
    Ok(Json(DeleteRepoResponse {
        id: repo_id,
        deleted: true,
    }))
}

pub(crate) async fn get_repo_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<RepoConfigResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let repo = state
        .metadata
        .repositories()
        .git_push_state(&owner, &repo_name, &user.id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;
    if repo.access.actor == RepositoryActor::Public {
        crate::repo_access::find_read_access(&state, &owner, &repo_name, Some(&user.id)).await?;
        return Err(ApiError::forbidden("repo membership required"));
    }
    let views = repo.repo_config.views();
    if !repo.access.can_read_view(views, views.full()) {
        return Err(ApiError::forbidden(
            "the repository's full view is required",
        ));
    }

    Ok(Json(RepoConfigResponse {
        config_hash: scope_domain::repo_config::repo_config_fingerprint(&repo.repo_config)
            .map_err(ApiError::internal)?,
        lifecycle_state: repo.lifecycle_state.into(),
        access: repository_access_response(repo.access),
        head_oid: repo.git_head.as_ref().map(|head| head.head_oid.clone()),
        vcs_backend: repo.vcs_backend.into(),
        config: repo.repo_config.into(),
    }))
}

pub(crate) async fn create_push_intent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> ApiError {
    let user = match require_scope_user(&state, &headers).await {
        Ok(user) => user,
        Err(error) => return error,
    };
    let access = crate::repo_access::find_read_access(&state, &owner, &repo_name, Some(&user.id));
    if let Err(error) = access.await {
        return error;
    }
    ApiError::conflict(format!(
        "{owner}/{repo_name} uses native Scope VCS, which does not take Git push intents; update the Scope CLI and rerun scope push --main, or push with git push"
    ))
}

pub(crate) async fn get_files(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<RepoFilesRequest>,
) -> Result<Json<Vec<RepoFileResponse>>, ApiError> {
    let version = RepoVersion::select(input.request, input.update)?;
    let viewer = Viewer::resolve(&state, &headers).await?;
    let view = input.view.map(ViewId::from);
    if let Some(RepoVersion::Request(request_id)) = &version {
        let read = RepoVersionRead {
            state: &state,
            viewer: &viewer,
            owner: &owner,
            repo: &repo_name,
            view,
        };
        return Ok(Json(repo_version_files(read, request_id).await?));
    }
    let repo =
        crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view).await?;
    let update = version.as_ref().and_then(RepoVersion::update);
    Ok(Json(crate::vcs::web::files(&state, &repo, update).await?))
}

pub(crate) async fn get_languages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<RepoLanguagesRequest>,
) -> Result<Json<Vec<RepoLanguageResponse>>, ApiError> {
    let viewer = Viewer::resolve(&state, &headers).await?;
    let view = input.view.map(ViewId::from);
    let repo =
        crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view).await?;
    Ok(Json(language_responses(
        &crate::vcs::web::file_sizes(&state, &repo).await?,
    )))
}

fn hidden_live_file(error: ApiError, version: Option<&RepoVersion>) -> ApiError {
    if version.is_none() && error.kind == crate::error::ErrorKind::NotFound {
        ApiError::not_found("file not found")
    } else {
        error
    }
}

pub(crate) async fn get_file_content(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<RepoFileContentRequest>,
    viewer: Viewer,
) -> Result<Json<RepoFileContentResponse>, ApiError> {
    let path = ScopePath::parse(format!("/{}", input.path)).map_err(ApiError::bad_request)?;
    if path == ScopePath::root() {
        return Err(ApiError::bad_request("file path is required"));
    }
    let version = RepoVersion::select(input.request, input.update)?;
    let view = input.view.map(ViewId::from);
    if let Some(RepoVersion::Request(request_id)) = &version {
        let read = RepoVersionRead {
            state: &state,
            viewer: &viewer,
            owner: &owner,
            repo: &repo_name,
            view,
        };
        return Ok(Json(repo_version_file(read, request_id, path).await?));
    }
    let repo = crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view)
        .await
        .map_err(|error| hidden_live_file(error, version.as_ref()))?;
    let update = version.as_ref().and_then(RepoVersion::update);
    Ok(Json(
        crate::vcs::web::file_content(&state, &repo, update, &path).await?,
    ))
}

pub(super) fn repo_summary_response(
    state: &AppState,
    summary: RepoSummaryRead,
) -> RepoSummaryResponse {
    let scope_api_contract::Views {
        zones,
        views: definitions,
    } = (&summary.views).into();
    RepoSummaryResponse {
        id: summary.id,
        git_remote_url: repository_git_remote_url(
            &state.git_public_url,
            summary
                .access
                .reader_view()
                .unwrap_or_else(|| summary.views.full()),
            &summary.owner_handle,
            &summary.name,
        ),
        owner_handle: summary.owner_handle,
        name: summary.name,
        description: summary.description,
        website_url: summary.website_url,
        lifecycle_state: summary.lifecycle_state.into(),
        vcs_backend: summary.vcs_backend.into(),
        change_version: summary.change_version,
        content_version: summary.content_version,
        access: repository_access_response(summary.access),
        zones,
        views: definitions,
        open_request_count: summary.open_request_count,
    }
}
