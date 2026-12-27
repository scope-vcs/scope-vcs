use super::extract::find_read_access;
use crate::{
    after_commit::AfterCommit, auth::Viewer, error::ApiError, persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
};
use scope_api_contract::{HomeResponse, PublishHome, validate_home};
use scope_postgres::db::HomeTarget;

fn home_target(target: &str) -> Result<HomeTarget, ApiError> {
    match target {
        "personal" => Ok(HomeTarget::Personal),
        "repository" => Ok(HomeTarget::Repository),
        "effective" => Ok(HomeTarget::Effective),
        _ => Err(ApiError::bad_request("unknown home target")),
    }
}

pub(crate) async fn get_home(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, target)): Path<(String, String, String)>,
) -> Result<Json<HomeResponse>, ApiError> {
    let repo_id = scope_domain::repository::repo_id(&owner, &name);
    let home = state
        .metadata
        .repositories()
        .home(
            &repo_id,
            viewer.user_id(),
            home_target(&target)?,
            repo_id == "adamblumoff/scope-vcs",
        )
        .await?;
    Ok(Json(HomeResponse {
        version: home.version,
        html: home.html,
        daily_merges: home.daily_merges,
    }))
}

pub(crate) async fn put_home(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((owner, name, target)): Path<(String, String, String)>,
    Json(input): Json<PublishHome>,
) -> Result<Json<HomeResponse>, ApiError> {
    let user_id = viewer
        .user_id()
        .ok_or_else(|| ApiError::unauthorized("sign in required"))?;
    let target = home_target(&target)?;
    let repo = find_read_access(&state, &owner, &name, Some(user_id)).await?;
    if let Some(html) = &input.html {
        validate_home(html).map_err(ApiError::bad_request)?;
    }
    let incarnation = repo.incarnation();
    let version = state
        .metadata
        .repositories()
        .publish_home(
            &incarnation,
            user_id,
            target,
            input.expected_version,
            input.html.as_deref(),
            unix_now()?,
        )
        .await?;
    state.after_commit([AfterCommit::home_invalidated(
        &incarnation,
        (target == HomeTarget::Personal).then_some(user_id),
    )]);
    Ok(Json(HomeResponse {
        version,
        html: input.html,
        daily_merges: None,
    }))
}
