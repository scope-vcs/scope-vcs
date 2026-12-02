use crate::{auth::scope::require_scope_user, error::ApiError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::{
    RepositoryDependencyCheckResponse, RepositoryDependencyFindingResponse,
    RepositoryDependencyGapResponse, RepositoryDependencyReportResponse,
    RepositoryFileDependencyMapResponse, RepositoryViewClosureMatrixResponse,
};
use scope_domain::{dependency_analysis::DependencyCheck, dependency_graph::DependencyGraph};
use scope_postgres::db::{DependencyGraphCacheKey, MaintainerDependencyGraphState};
use serde::Deserialize;
use std::{ops::RangeInclusive, sync::Arc};

const DEFAULT_FILE_DEPTH: usize = 3;
const FILE_DEPTH_RANGE: RangeInclusive<usize> = 1..=10;
const DEFAULT_FILE_LIMIT: usize = 100;
const FILE_LIMIT_RANGE: RangeInclusive<usize> = 1..=500;
const MAX_FILE_PATH_BYTES: usize = 4096;
const CLOSURE_SAMPLES_PER_CELL: usize = 20;

#[derive(Deserialize)]
pub(crate) struct DependencyFileQuery {
    path: String,
    depth: Option<usize>,
    limit: Option<usize>,
}

pub(crate) async fn get_repository_dependencies(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<RepositoryDependencyCheckResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let check = state
        .metadata
        .repositories()
        .dependency_check(&owner, &repo_name, &user.id)
        .await?
        .ok_or_else(|| ApiError::not_found("repository dependency check not found"))?;
    Ok(Json(dependency_check_response(check)))
}

pub(crate) async fn get_repository_dependency_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<DependencyFileQuery>,
) -> Result<Json<RepositoryFileDependencyMapResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let path = dependency_file_path(&query.path)?;
    let depth = bounded(query.depth, DEFAULT_FILE_DEPTH, FILE_DEPTH_RANGE, "depth")?;
    let limit = bounded(query.limit, DEFAULT_FILE_LIMIT, FILE_LIMIT_RANGE, "limit")?;
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let graph = cached_graph(&state, graph_state.graph_key.as_ref()).await?;
    Ok(Json(RepositoryFileDependencyMapResponse {
        status: graph_state.status.into(),
        commit_oid: graph.as_ref().map(|graph| graph.commit_oid.clone()),
        file: graph
            .and_then(|graph| graph.file_map(path, depth, limit))
            .map(Into::into),
        error: graph_state.error,
    }))
}

pub(crate) async fn get_repository_dependency_closure(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
) -> Result<Json<RepositoryViewClosureMatrixResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let matrix = cached_graph(&state, graph_state.graph_key.as_ref())
        .await?
        .map(|graph| graph.view_closure_matrix(&graph_state.repo_config, CLOSURE_SAMPLES_PER_CELL))
        .transpose()
        .map_err(ApiError::internal)?;
    Ok(Json(RepositoryViewClosureMatrixResponse {
        status: graph_state.status.into(),
        matrix: matrix.map(Into::into),
        error: graph_state.error,
    }))
}

async fn maintainer_graph_state(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    user_id: &str,
) -> Result<MaintainerDependencyGraphState, ApiError> {
    state
        .metadata
        .repositories()
        .maintainer_dependency_graph_state(owner, repo_name, user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("repository dependency map not found"))
}

async fn cached_graph(
    state: &AppState,
    key: Option<&DependencyGraphCacheKey>,
) -> Result<Option<Arc<DependencyGraph>>, ApiError> {
    let Some(key) = key else {
        return Ok(None);
    };
    let repositories = state.metadata.repositories();
    state
        .dependency_graphs
        .load_or_fetch(key, || repositories.load_dependency_graph(key))
        .await
        .map_err(ApiError::from)
}

fn dependency_file_path(raw: &str) -> Result<&str, ApiError> {
    let path = raw.strip_prefix('/').unwrap_or(raw);
    let valid = !path.is_empty()
        && path.len() <= MAX_FILE_PATH_BYTES
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."));
    if valid {
        Ok(path)
    } else {
        Err(ApiError::bad_request("invalid dependency file path"))
    }
}

fn bounded(
    value: Option<usize>,
    default: usize,
    range: RangeInclusive<usize>,
    name: &str,
) -> Result<usize, ApiError> {
    let value = value.unwrap_or(default);
    if range.contains(&value) {
        Ok(value)
    } else {
        Err(ApiError::bad_request(format!(
            "dependency file {name} must be between {} and {}",
            range.start(),
            range.end()
        )))
    }
}

fn dependency_check_response(check: DependencyCheck) -> RepositoryDependencyCheckResponse {
    RepositoryDependencyCheckResponse {
        status: check.status.into(),
        report: check
            .report
            .map(|report| RepositoryDependencyReportResponse {
                commit_oid: report.commit_oid,
                analyzer_version: report.analyzer_version,
                analyzed_file_count: report.analyzed_file_count,
                unsupported_files: report.unsupported_files,
                gaps: report
                    .gaps
                    .into_iter()
                    .map(|gap| RepositoryDependencyGapResponse {
                        path: gap.path,
                        reason: gap.reason,
                    })
                    .collect(),
                findings: report
                    .findings
                    .into_iter()
                    .map(|finding| RepositoryDependencyFindingResponse {
                        source_path: finding.source_path,
                        target_path: finding.target_path,
                        source_label: finding.source_label.into(),
                        target_label: finding.target_label.into(),
                        exposed_views: finding.exposed_views.into_iter().map(Into::into).collect(),
                        severity: finding.severity.into(),
                    })
                    .collect(),
                affected_source_count: report.affected_source_count,
                anyone_crossing_count: report.anyone_crossing_count,
            }),
        error: check.error,
    }
}
