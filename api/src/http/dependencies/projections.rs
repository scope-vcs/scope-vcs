use crate::{
    auth::scope::require_scope_user, dependency_analysis::cached_dependency_graph, error::ApiError,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::RepositoryDependencyProjectionsResponse;
use scope_domain::{
    dependency_graph::{DependencyGraph, ViewProjectionSummary, compare_view_projection},
    repo_config::RepoConfig,
};
use scope_postgres::db::ViewDependencyProjectionRecord;

pub(crate) async fn get_repository_dependency_projections(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<RepositoryDependencyProjectionsResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let (full_state, records) = state
        .metadata
        .repositories()
        .maintainer_view_dependency_projections(&owner, &repo_name, &user.id)
        .await?
        .ok_or_else(|| ApiError::not_found("repository dependency projections not found"))?;
    let full_graph = cached_dependency_graph(&state, full_state.graph_key.as_ref()).await?;
    let mut projections = Vec::with_capacity(records.len());
    for record in records {
        let view_graph = cached_dependency_graph(&state, record.graph_key.as_ref()).await?;
        projections.push(
            projection_summary(
                &full_state.repo_config,
                full_graph.as_deref(),
                view_graph.as_deref(),
                record,
            )?
            .into(),
        );
    }
    Ok(Json(RepositoryDependencyProjectionsResponse {
        status: full_state.status.into(),
        commit_oid: full_graph.as_ref().map(|graph| graph.commit_oid.clone()),
        projections,
        error: full_state.error,
    }))
}

fn projection_summary(
    config: &RepoConfig,
    full_graph: Option<&DependencyGraph>,
    view_graph: Option<&DependencyGraph>,
    record: ViewDependencyProjectionRecord,
) -> Result<ViewProjectionSummary, ApiError> {
    let divergent_resolutions = match (full_graph, view_graph) {
        (Some(full), Some(view)) if full.commit_oid == view.commit_oid => {
            compare_view_projection(full, view, config, &record.view_id)
                .map_err(ApiError::internal)?
        }
        _ => Vec::new(),
    };
    let view_name = config
        .views()
        .get(&record.view_id)
        .map(|view| view.name.clone())
        .unwrap_or_else(|| record.view_id.as_str().to_string());
    Ok(ViewProjectionSummary {
        view_id: record.view_id,
        view_name,
        status: record.status,
        view_manifest_hash: record.view_manifest_hash,
        node_count: view_graph.map_or(0, |graph| graph.nodes.len()),
        edge_count: view_graph.map_or(0, |graph| graph.forward_targets.len()),
        gap_count: view_graph.map_or(0, |graph| graph.gaps.len()),
        divergent_resolutions,
        error: record.error,
    })
}
