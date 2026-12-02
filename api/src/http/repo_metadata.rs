use crate::after_commit::AfterCommit;
use crate::{
    auth::scope::require_scope_user, error::ApiError, repo_events::RepoChangeReason,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::{RepoSummaryResponse, UpdateRepoMetadataRequest};

pub(crate) async fn update_repo_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Json(input): Json<UpdateRepoMetadataRequest>,
) -> Result<Json<RepoSummaryResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    crate::repo_access::find_read_access(&state, &owner, &repo_name, Some(&user.id)).await?;
    let update = state
        .metadata
        .repositories()
        .update_repository_metadata(
            &owner,
            &repo_name,
            &user.id,
            input.description,
            input.website_url,
        )
        .await?;
    if update.changed {
        state.after_commit([AfterCommit::repo_change(
            &update.record.incarnation(),
            update.record.change_version,
            RepoChangeReason::MetadataUpdated,
        )]);
    }
    let summary = state
        .metadata
        .repositories()
        .repo_summary(&owner, &repo_name, Some(&user.id))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;
    Ok(Json(super::repos::repo_summary_response(&state, summary)))
}
