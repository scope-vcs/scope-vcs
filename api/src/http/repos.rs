use crate::after_commit::AfterCommit;
use crate::{
    auth::{
        scope::{caller_event_source, optional_scope_user, require_scope_user},
        tokens::{generate_first_push_token, generate_git_push_token},
        viewer::Viewer,
    },
    error::ApiError,
    git::repository_git::RepositoryGit,
    http::repo_versions::{RepoVersion, RepoVersionRead, repo_version_file, repo_version_files},
    http::responses::*,
    persistence::unix_now,
    push_intents::repo_config_fingerprint,
    repo_events::RepoChangeReason,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::{
    CreatePushIntentRequest, CreatePushIntentResponse, CreateRepoRequest, CreateRepoResponse,
    OwnerProfileResponse, RepoConfigResponse, RepoSummaryResponse,
};
use scope_domain::landing_file::{MAX_REPOSITORY_LANDING_FILE_BYTES, REPOSITORY_LANDING_FILE_PATH};
use scope_domain::policy::ScopePath;
use scope_domain::repository::{VcsBackend, access::RepositoryActor};
use scope_domain::{projection::NativeCommitLabels, views::ViewId};
use scope_postgres::db::RepoSummaryRead;
use scope_product_analytics::ProductEvent;
use tracing::Instrument as _;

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
    let vcs_backend = input.vcs_backend.map(Into::into).unwrap_or_else(|| {
        if state.native_vcs_enabled {
            VcsBackend::Native
        } else {
            VcsBackend::Git
        }
    });
    if vcs_backend == VcsBackend::Native && !state.native_vcs_enabled {
        return Err(ApiError::bad_request(
            "native Scope VCS is not enabled on this server",
        ));
    }
    let default_zone = input.file_default_zone.map(Into::into).unwrap_or_else(|| {
        scope_domain::views::Views::builtin()
            .full_only_zone()
            .clone()
    });
    let git_origin: &str = &state.git_public_url;
    let cleanup_state = state.clone();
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
                vcs_backend,
                init_tokens: (token, push_token),
                now_unix: now,
            },
            move |cleanup| crate::git::storage::delete_repo_storage(&cleanup_state, cleanup),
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
        config_hash: repo_config_fingerprint(&repo.repo_config)?,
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
    Json(input): Json<CreatePushIntentRequest>,
) -> Result<Json<CreatePushIntentResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let intent = crate::use_cases::push_intent::create_push_intent(
        &state, &owner, &repo_name, &user.id, input,
    )
    .await?;
    Ok(Json(CreatePushIntentResponse {
        token: intent.token,
        base_head_oid: intent.base_head_oid.map(git_oid_response).transpose()?,
        expires_at_unix: intent.expires_at_unix,
        lands_as_request: intent.lands_as_request,
    }))
}

pub(crate) async fn get_projection_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<ProjectionPreviewRequest>,
) -> Result<Json<ProjectionPreviewResponse>, ApiError> {
    let user = optional_scope_user(&state, &headers).await?;
    let repo = state
        .metadata
        .repositories()
        .repository_read_policy(
            &owner,
            &repo_name,
            user.as_ref().map(|user| user.id.as_str()),
        )
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;
    let view: ViewId = input.view.into();
    if !repo.context.can_read_view(&view) {
        return Err(ApiError::forbidden("view access required"));
    }
    let include_private_counts = repo.context.reads_full_view();
    let incarnation = repo.context.incarnation();
    let source = state
        .metadata
        .repositories()
        .repository_projection_source(&incarnation, repo.context.record.content_version)
        .await?;
    let projection = source.project(&repo.context.views, &view);
    let commits = projection
        .commits
        .iter()
        .filter_map(|commit| match &commit.materialization {
            scope_domain::projection::ProjectionMaterialization::PreserveGitCommit {
                oid,
                parent_oids,
                tree_oid,
            } => Some(scope_domain::projection::NativeRequestCommit {
                oid: oid.clone(),
                parent_oids: parent_oids.clone(),
                tree_oid: tree_oid.clone(),
                changed_paths: Vec::new(),
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    let native_details = crate::use_cases::native_commit_details::native_commit_details(
        &state,
        &incarnation,
        NativeCommitLabels::new([], repo.policy.clone(), repo.context.views.clone()),
        &commits,
    )
    .await?;

    Ok(Json(projection_preview_response(
        &repo,
        &source,
        &view,
        include_private_counts,
        &native_details,
    )?))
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
    if !matches!(version, Some(RepoVersion::Request(_)))
        && let Some(repo) =
            crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view.clone())
                .await?
    {
        let update = version.as_ref().and_then(RepoVersion::update);
        return Ok(Json(crate::vcs::web::files(&state, &repo, update).await?));
    }
    if let Some(version) = version {
        let read = RepoVersionRead {
            state: &state,
            viewer: &viewer,
            owner: &owner,
            repo: &repo_name,
            view,
        };
        return Ok(Json(repo_version_files(read, version).await?));
    }
    let files = state
        .metadata
        .repositories()
        .repo_live_files(&owner, &repo_name, viewer.user_id(), view.as_ref())
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;

    Ok(Json(projection_file_responses(files)))
}

pub(crate) async fn get_languages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<RepoLanguagesRequest>,
) -> Result<Json<Vec<RepoLanguageResponse>>, ApiError> {
    let viewer = Viewer::resolve(&state, &headers).await?;
    let view = input.view.map(ViewId::from);
    if let Some(repo) =
        crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view.clone())
            .await?
    {
        return Ok(Json(language_responses(
            &crate::vcs::web::file_sizes(&state, &repo).await?,
        )));
    }
    let files = state
        .metadata
        .repositories()
        .repo_live_file_sizes(&owner, &repo_name, viewer.user_id(), view.as_ref())
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;

    Ok(Json(language_responses(&files)))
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
    if !matches!(version, Some(RepoVersion::Request(_)))
        && let Some(repo) =
            crate::vcs::web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view.clone())
                .await
                .map_err(|error| hidden_live_file(error, version.as_ref()))?
    {
        let update = version.as_ref().and_then(RepoVersion::update);
        let file = crate::vcs::web::file_content(&state, &repo, update, &path);
        return Ok(Json(file.await?));
    }
    if let Some(version) = version {
        let read = RepoVersionRead {
            state: &state,
            viewer: &viewer,
            owner: &owner,
            repo: &repo_name,
            view,
        };
        return Ok(Json(repo_version_file(read, version, path).await?));
    }
    let projected = state
        .metadata
        .repositories()
        .repo_live_file_with_landing_content(
            &owner,
            &repo_name,
            viewer.user_id(),
            view.as_ref(),
            &path,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    let span = tracing::info_span!(
        "repo_file_content",
        owner = %owner,
        repo_name = %repo_name,
        file_path = %path.as_str(),
    );
    let content = if path.as_str() == REPOSITORY_LANDING_FILE_PATH {
        if projected.projected.blob.size_bytes > MAX_REPOSITORY_LANDING_FILE_BYTES as u64 {
            crate::http::file_diffs::binary_content_response(
                &projected.projected.blob.git_oid,
                projected.projected.blob.size_bytes,
            )
        } else {
            let landing_file = projected.landing_file.as_ref().ok_or_else(|| {
                tracing::error!(
                    owner,
                    repo_name,
                    file_path = REPOSITORY_LANDING_FILE_PATH,
                    oid = projected.projected.blob.git_oid,
                    "repository landing file snapshot is missing"
                );
                ApiError::internal_message("repository landing file snapshot requires rebuild")
            })?;
            if let Err(error) = landing_file.verify_source(&projected.projected.blob) {
                tracing::error!(
                    owner,
                    repo_name,
                    file_path = REPOSITORY_LANDING_FILE_PATH,
                    oid = projected.projected.blob.git_oid,
                    %error,
                    "repository landing file snapshot failed verification"
                );
                return Err(ApiError::from(error));
            }
            crate::http::file_diffs::review_content_response_for_bytes(
                &projected.projected.blob.git_oid,
                &landing_file.content_bytes,
            )
        }
    } else {
        let incarnation = state
            .metadata
            .repositories()
            .repository_access(&owner, &repo_name, None)
            .await?
            .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?
            .incarnation();
        let git = RepositoryGit::load(&state, &incarnation).await?;
        crate::http::file_diffs::review_content_response_for_blob(
            &state,
            &projected.projected.blob,
            git.git_head
                .as_ref()
                .map(|head| (git.incarnation.clone(), head)),
        )
        .instrument(span)
        .await?
    };

    Ok(Json(RepoFileContentResponse {
        path: projected.projected.file.path.as_str().to_string(),
        oid: projected.projected.file.oid,
        label: projected.projected.file.label.into(),
        size_bytes: projected.projected.blob.size_bytes,
        content,
    }))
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
