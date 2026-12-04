use super::maintainer_graph_state;
use crate::{
    auth::scope::require_scope_user, dependency_analysis::cached_dependency_graph, error::ApiError,
    state::AppState,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use scope_api_contract::{
    RepositoryDependencyReachabilityResponse, RepositoryVisibilityWhatIfRequest,
    RepositoryVisibilityWhatIfResponse,
};
use scope_domain::{
    dependency_analysis::DependencyAnalysisError,
    dependency_graph::{
        DependencyNodeKind, ReachabilityProfile, VisibilityMove, discover_roots_from_paths,
        sorted_roots,
    },
};
use serde::Deserialize;
use std::ops::RangeInclusive;

const WHAT_IF_MOVES: RangeInclusive<usize> = 1..=64;
const WHAT_IF_SAMPLES_PER_CELL: usize = 20;

#[derive(Deserialize)]
pub(crate) struct ReachabilityQuery {
    profile: Option<String>,
}

pub(crate) async fn get_repository_dependency_reachability(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<ReachabilityQuery>,
) -> Result<Json<RepositoryDependencyReachabilityResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let graph_state = maintainer_graph_state(&state, &owner, &repo_name, &user.id).await?;
    let profile = reachability_profile(query.profile.as_deref())?;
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
            graph.compute_reachability(&roots, profile)
        });
    Ok(Json(RepositoryDependencyReachabilityResponse {
        status: graph_state.status.into(),
        reachability: reachability.map(Into::into),
        error: graph_state.error,
    }))
}

pub(crate) async fn simulate_visibility_what_if(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<RepositoryVisibilityWhatIfResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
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
