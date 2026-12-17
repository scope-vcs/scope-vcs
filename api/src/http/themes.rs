use super::extract::find_read_access;
use crate::{
    after_commit::AfterCommit, auth::Viewer, error::ApiError, persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
};
use scope_api_contract::{PublishTheme, ThemeResponse, validate_account_theme, validate_theme};
use scope_postgres::db::{RepoThemeTarget, ThemeRead};

fn user_id(viewer: &Viewer) -> Result<&str, ApiError> {
    viewer
        .user_id()
        .ok_or_else(|| ApiError::unauthorized("sign in required"))
}

fn repo_target(target: &str) -> Result<RepoThemeTarget, ApiError> {
    match target {
        "personal" => Ok(RepoThemeTarget::Personal),
        "repository" => Ok(RepoThemeTarget::Repository),
        _ => Err(ApiError::bad_request("unknown theme target")),
    }
}

fn response(ThemeRead { version, theme }: ThemeRead) -> Json<ThemeResponse> {
    Json(ThemeResponse { version, theme })
}

pub(crate) async fn get_account_theme(
    State(state): State<AppState>,
    viewer: Viewer,
) -> Result<Json<ThemeResponse>, ApiError> {
    let theme = state
        .metadata
        .auth()
        .account_theme(user_id(&viewer)?)
        .await?;
    Ok(response(theme))
}

pub(crate) async fn put_account_theme(
    State(state): State<AppState>,
    viewer: Viewer,
    Json(input): Json<PublishTheme>,
) -> Result<Json<ThemeResponse>, ApiError> {
    let user_id = user_id(&viewer)?;
    if let Some(theme) = &input.theme {
        validate_account_theme(theme).map_err(ApiError::bad_request)?;
    }
    let version = state
        .metadata
        .auth()
        .publish_account_theme(
            user_id,
            input.expected_version,
            input.theme.as_deref(),
            unix_now()?,
        )
        .await?;
    Ok(Json(ThemeResponse {
        version,
        theme: input.theme,
    }))
}

pub(crate) async fn get_repo_theme(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, target)): Path<(String, String, String)>,
) -> Result<Json<ThemeResponse>, ApiError> {
    let repo_id = scope_domain::repository::repo_id(&owner, &name);
    let theme = state
        .metadata
        .repositories()
        .theme(&repo_id, viewer.user_id(), repo_target(&target)?)
        .await?;
    Ok(response(theme))
}

pub(crate) async fn put_repo_theme(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, target)): Path<(String, String, String)>,
    Json(input): Json<PublishTheme>,
) -> Result<Json<ThemeResponse>, ApiError> {
    let user_id = user_id(&viewer)?;
    let target = repo_target(&target)?;
    let repo = find_read_access(&state, &owner, &name, Some(user_id)).await?;
    if let Some(theme) = &input.theme {
        validate_theme(theme).map_err(ApiError::bad_request)?;
    }
    let incarnation = repo.incarnation();
    let personal_user_id = matches!(target, RepoThemeTarget::Personal).then_some(user_id);
    let version = state
        .metadata
        .repositories()
        .publish_theme(
            &incarnation,
            user_id,
            target,
            input.expected_version,
            input.theme.as_deref(),
            unix_now()?,
        )
        .await?;
    state.after_commit([AfterCommit::theme_invalidated(
        &incarnation,
        personal_user_id,
    )]);
    Ok(Json(ThemeResponse {
        version,
        theme: input.theme,
    }))
}
