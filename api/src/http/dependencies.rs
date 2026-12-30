use crate::{
    auth::Viewer,
    dependency_analysis::{
        RequestDependencyDiff, cached_dependency_graph, request_dependency_diff,
    },
    error::ApiError,
    http::extract::find_read_access,
    http::{
        extract::{RepoPath, RequestPath, ScopeUser, WithBody},
        requests::visible_request_change,
    },
    state::AppState,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
};
use scope_api_contract::{
    RepositoryDependencyCheckStatus, RepositoryDependencyProjectionsResponse,
    RepositoryDependencyReachabilityResponse, RepositoryFileDependencyMapResponse,
    RepositoryRequestDependencyDiffResponse, RepositoryViewClosureMatrixResponse,
    RepositoryViewFileDependencyMapResponse, RepositoryVisibilityWhatIfRequest,
    RepositoryVisibilityWhatIfResponse,
};
use scope_domain::{
    dependency_analysis::DependencyAnalysisError,
    dependency_graph::{
        DependencyGraph, DependencyNodeKind, ReachabilityProfile, ViewProjectionSummary,
        VisibilityMove, compare_matching_view_projection, discover_roots_from_paths,
        resolve_loaded_view_projection_status, sorted_roots,
    },
    policy::ScopePath,
    repo_config::RepoConfig,
    views::ViewId,
};
use scope_postgres::{
    db::{MaintainerDependencyGraphState, ProjectedViewGraphState, ViewDependencyProjectionRecord},
    error::PostgresErrorKind,
};
use serde::Deserialize;
use std::ops::RangeInclusive;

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

pub(crate) async fn get_repository_dependency_file(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    Query(query): Query<DependencyFileQuery>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryFileDependencyMapResponse>, ApiError> {
    let path = dependency_file_path(&query.path)?;
    let depth = bounded(query.depth, DEFAULT_FILE_DEPTH, FILE_DEPTH_RANGE, "depth")?;
    let limit = bounded(query.limit, DEFAULT_FILE_LIMIT, FILE_LIMIT_RANGE, "limit")?;
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let graph = cached_dependency_graph(&state, graph_state.graph_key.as_ref()).await?;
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
    Path((owner, repo_name)): RepoPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryViewClosureMatrixResponse>, ApiError> {
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let matrix = cached_dependency_graph(&state, graph_state.graph_key.as_ref())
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

const WHAT_IF_MOVES: RangeInclusive<usize> = 1..=64;
const WHAT_IF_SAMPLES_PER_CELL: usize = 20;

#[derive(Deserialize)]
pub(crate) struct ReachabilityQuery {
    profile: Option<String>,
    path: Option<String>,
}

pub(crate) async fn get_repository_dependency_reachability(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    Query(query): Query<ReachabilityQuery>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryDependencyReachabilityResponse>, ApiError> {
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let profile = reachability_profile(query.profile.as_deref())?;
    let path = query
        .path
        .as_deref()
        .map(dependency_file_path)
        .transpose()?;
    let reachability = cached_dependency_graph(&state, graph_state.graph_key.as_ref())
        .await?
        .map(|graph| {
            let paths = graph
                .nodes
                .iter()
                .filter(|node| node.kind == DependencyNodeKind::File)
                .map(|node| node.key.clone())
                .collect::<Vec<_>>();
            let roots = sorted_roots(
                graph
                    .roots
                    .iter()
                    .cloned()
                    .chain(discover_roots_from_paths(&paths, &graph_state.repo_config)),
            );
            let reachability = graph.compute_reachability(&roots, profile);
            match path {
                Some(path) => reachability.for_file(path),
                None => reachability,
            }
        });
    Ok(Json(RepositoryDependencyReachabilityResponse {
        status: graph_state.status.into(),
        reachability: reachability.map(Into::into),
        error: graph_state.error,
    }))
}

pub(crate) async fn simulate_visibility_what_if(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    WithBody(ScopeUser(user), body): WithBody<ScopeUser, Bytes>,
) -> Result<Json<RepositoryVisibilityWhatIfResponse>, ApiError> {
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let input: RepositoryVisibilityWhatIfRequest =
        serde_json::from_slice(&body).map_err(ApiError::bad_request)?;
    let moves = what_if_moves(input)?;
    let what_if = cached_dependency_graph(&state, graph_state.graph_key.as_ref())
        .await?
        .map(|graph| {
            graph.simulate_visibility_what_if(
                &graph_state.repo_config,
                &moves,
                WHAT_IF_SAMPLES_PER_CELL,
            )
        })
        .transpose()
        .map_err(what_if_error)?;
    Ok(Json(RepositoryVisibilityWhatIfResponse {
        status: graph_state.status.into(),
        what_if: what_if.map(Into::into),
        error: graph_state.error,
    }))
}

fn reachability_profile(raw: Option<&str>) -> Result<ReachabilityProfile, ApiError> {
    match raw {
        None | Some("all" | "All") => Ok(ReachabilityProfile::All),
        Some("production" | "Production") => Ok(ReachabilityProfile::Production),
        Some(_) => Err(ApiError::bad_request(
            "dependency reachability profile must be all or production",
        )),
    }
}

fn what_if_moves(
    input: RepositoryVisibilityWhatIfRequest,
) -> Result<Vec<VisibilityMove>, ApiError> {
    if !WHAT_IF_MOVES.contains(&input.moves.len()) {
        return Err(ApiError::bad_request(format!(
            "visibility what-if needs between {} and {} moves",
            WHAT_IF_MOVES.start(),
            WHAT_IF_MOVES.end()
        )));
    }
    Ok(input
        .into_moves()
        .into_iter()
        .map(|visibility_move| VisibilityMove {
            path: visibility_move
                .path
                .strip_prefix('/')
                .map(str::to_owned)
                .unwrap_or(visibility_move.path),
            target_zone: visibility_move.target_zone,
        })
        .collect())
}

fn what_if_error(error: DependencyAnalysisError) -> ApiError {
    match error {
        DependencyAnalysisError::UnknownZone(_) | DependencyAnalysisError::InvalidPath(_) => {
            ApiError::bad_request(error.to_string())
        }
        DependencyAnalysisError::MissingCommit
        | DependencyAnalysisError::MissingAnalyzerVersion
        | DependencyAnalysisError::MissingGapReason
        | DependencyAnalysisError::UnknownView(_) => ApiError::internal(error),
    }
}

pub(crate) async fn get_repository_dependency_projections(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryDependencyProjectionsResponse>, ApiError> {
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
    let comparison = compare_matching_view_projection(
        full_graph,
        view_graph,
        record.status,
        config,
        &record.view_id,
    )
    .map_err(ApiError::internal)?;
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
        comparison_available: comparison.is_some(),
        divergent_resolutions: comparison.unwrap_or_default(),
        error: record.error,
    })
}

pub(crate) async fn get_request_dependency_diff(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryRequestDependencyDiffResponse>, ApiError> {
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
        RequestDependencyDiff::Incomplete(diff, reason) => {
            RepositoryRequestDependencyDiffResponse {
                status: RepositoryDependencyCheckStatus::Ready,
                diff: Some(diff.into()),
                error: Some(reason.to_owned()),
            }
        }
        RequestDependencyDiff::Unavailable(reason) => RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Unsupported,
            diff: None,
            error: Some(reason.to_owned()),
        },
        RequestDependencyDiff::Failed(error) => RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Failed,
            diff: None,
            error: Some(error.to_owned()),
        },
    }))
}

const VIEW_FILE_NOT_FOUND: &str = "repository file dependency map not found";

pub(crate) async fn get_repository_view_dependency_file(
    State(state): State<AppState>,
    Path((owner, repo_name, view)): Path<(String, String, String)>,
    Query(query): Query<DependencyFileQuery>,
    viewer: Viewer,
) -> Result<Json<RepositoryViewFileDependencyMapResponse>, ApiError> {
    let view_id = ViewId::parse(&view).map_err(|_| view_file_not_found())?;
    let path = dependency_file_path(&query.path)?;
    let scope_path = ScopePath::parse(format!("/{path}")).map_err(|_| view_file_not_found())?;
    let depth = bounded(query.depth, DEFAULT_FILE_DEPTH, FILE_DEPTH_RANGE, "depth")?;
    let limit = bounded(query.limit, DEFAULT_FILE_LIMIT, FILE_LIMIT_RANGE, "limit")?;
    let viewer = viewer.user_id();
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
    let status = resolve_loaded_view_projection_status(graph_state.status, graph.is_some());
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
        status: status.into(),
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
