use crate::{
    auth::viewer::Viewer,
    error::ApiError,
    http::{
        file_diffs::formatted_file_diff,
        responses::{
            HistoryEntryFileDiffRequest, HistoryEntryRequest, HistoryPageRequest,
            ReviewFileDiffResponse, repo_scope_path,
        },
    },
    state::AppState,
    vcs::web,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};

pub(crate) async fn get_history_page(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<HistoryPageRequest>,
    viewer: Viewer,
) -> Result<Json<crate::http::responses::HistoryPageResponse>, ApiError> {
    let view = input.view.map(Into::into);
    let repo = web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view).await?;
    Ok(Json(
        web::history_page(
            &state,
            &repo,
            input.feed.unwrap_or_default(),
            input.before.as_deref(),
            input.search.as_deref(),
        )
        .await?,
    ))
}

pub(crate) async fn get_history_entry(
    State(state): State<AppState>,
    Path((owner, repo_name, entry_id)): Path<(String, String, String)>,
    Query(input): Query<HistoryEntryRequest>,
    viewer: Viewer,
) -> Result<Json<crate::http::responses::HistoryEntryDetailResponse>, ApiError> {
    let view = input.view.map(Into::into);
    let repo = web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view).await?;
    Ok(Json(web::history_entry(&state, &repo, &entry_id).await?))
}

pub(crate) async fn get_history_entry_file_diff(
    State(state): State<AppState>,
    Path((owner, repo_name, entry_id)): Path<(String, String, String)>,
    Query(input): Query<HistoryEntryFileDiffRequest>,
    viewer: Viewer,
) -> Result<Json<ReviewFileDiffResponse>, ApiError> {
    let view = input.view.map(Into::into);
    let repo = web::web_repo(&state, viewer.user_id(), &owner, &repo_name, view).await?;
    if input.commit_oid.is_some() || input.visibility_change.is_some() {
        return Err(ApiError::not_found("file not found"));
    }
    let path = repo_scope_path(&input.path)?;
    let diff = web::history_file_diff(&state, &repo, &entry_id, &path).await?;
    Ok(Json(formatted_file_diff(diff, input.format)))
}
