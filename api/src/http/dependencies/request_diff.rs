use super::maintainer_graph_state;
use crate::{
    auth::scope::require_scope_user,
    dependency_analysis::{RequestDependencyDiff, request_dependency_diff},
    error::ApiError,
    http::requests::visible_request_change,
    repo_access::find_read_access,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::{
    RepositoryDependencyCheckStatus, RepositoryRequestDependencyDiffResponse,
};

pub(crate) async fn get_request_dependency_diff(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
) -> Result<Json<RepositoryRequestDependencyDiffResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let repo = find_read_access(&state, &owner, &repo_name, Some(&user.id)).await?;
    let (request, _) = visible_request_change(&state, &repo, Some(&user.id), &request_id).await?;
    let diff = request_dependency_diff(
        &state,
        &repo.incarnation(),
        &request,
        &graph_state.repo_config,
        graph_state.graph_key.as_ref(),
    )
    .await?;
    Ok(Json(match diff {
        RequestDependencyDiff::Pending => RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Pending,
            diff: None,
            error: None,
        },
        RequestDependencyDiff::Ready(diff) => RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Ready,
            diff: Some(diff.into()),
            error: None,
        },
        RequestDependencyDiff::Failed(error) => RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Failed,
            diff: None,
            error: Some(error.to_owned()),
        },
    }))
}
