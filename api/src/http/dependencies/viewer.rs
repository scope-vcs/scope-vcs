use super::{
    DEFAULT_FILE_DEPTH, DEFAULT_FILE_LIMIT, DependencyFileQuery, FILE_DEPTH_RANGE,
    FILE_LIMIT_RANGE, bounded, dependency_file_path,
};
use crate::{
    auth::scope::optional_scope_user, dependency_analysis::cached_dependency_graph,
    error::ApiError, state::AppState,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::RepositoryViewFileDependencyMapResponse;
use scope_domain::{dependency_analysis::DependencyCheckStatus, policy::ScopePath, views::ViewId};
use scope_postgres::{db::ProjectedViewGraphState, error::PostgresErrorKind};

const VIEW_FILE_NOT_FOUND: &str = "repository file dependency map not found";

pub(crate) async fn get_repository_view_dependency_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, view)): Path<(String, String, String)>,
    Query(query): Query<DependencyFileQuery>,
) -> Result<Json<RepositoryViewFileDependencyMapResponse>, ApiError> {
    let user = optional_scope_user(&state, &headers).await?;
    let view_id = ViewId::parse(&view).map_err(|_| view_file_not_found())?;
    let path = dependency_file_path(&query.path)?;
    let scope_path = ScopePath::parse(format!("/{path}")).map_err(|_| view_file_not_found())?;
    let depth = bounded(query.depth, DEFAULT_FILE_DEPTH, FILE_DEPTH_RANGE, "depth")?;
    let limit = bounded(query.limit, DEFAULT_FILE_LIMIT, FILE_LIMIT_RANGE, "limit")?;
    let viewer = user.as_ref().map(|user| user.id.as_str());
    let mut graph_state =
        readable_view_graph_state(&state, &owner, &repo_name, viewer, &view_id, &scope_path)
            .await?;
    let mut graph = cached_dependency_graph(&state, graph_state.graph_key.as_ref()).await?;
    if graph.is_none() && graph_state.graph_key.is_some() {
        graph_state =
            readable_view_graph_state(&state, &owner, &repo_name, viewer, &view_id, &scope_path)
                .await?;
        graph = cached_dependency_graph(&state, graph_state.graph_key.as_ref()).await?;
    }
    if graph.is_none() && graph_state.status == DependencyCheckStatus::Ready {
        graph_state.status = DependencyCheckStatus::Pending;
    }
    let file = match graph {
        Some(graph) => Some(
            graph
                .file_map(path, depth, limit)
                .ok_or_else(view_file_not_found)?
                .into(),
        ),
        None => None,
    };
    Ok(Json(RepositoryViewFileDependencyMapResponse {
        view: graph_state.view_id.into(),
        status: graph_state.status.into(),
        file,
        error: graph_state.error,
    }))
}

async fn readable_view_graph_state(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    viewer_user_id: Option<&str>,
    view_id: &ViewId,
    path: &ScopePath,
) -> Result<ProjectedViewGraphState, ApiError> {
    match state
        .metadata
        .repositories()
        .projected_view_dependency_graph_state(
            owner,
            repo_name,
            viewer_user_id,
            Some(view_id),
            Some(path),
        )
        .await
    {
        Ok(Some(graph_state)) => Ok(graph_state),
        Ok(None) => Err(view_file_not_found()),
        Err(error) if error.kind == PostgresErrorKind::PermissionDenied => {
            Err(view_file_not_found())
        }
        Err(error) => Err(error.into()),
    }
}

fn view_file_not_found() -> ApiError {
    ApiError::not_found(VIEW_FILE_NOT_FOUND)
}
