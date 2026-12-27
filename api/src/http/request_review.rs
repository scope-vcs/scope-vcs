use crate::{
    auth::Viewer,
    error::ApiError,
    http::{
        file_diffs::formatted_file_diff,
        requests::{read_policy, visible_request_change},
        responses::{
            RequestFileDiffRequest, ReviewFileDiffFormat, ReviewFileDiffResponse,
            recorded_actor_response,
        },
    },
    state::AppState,
    use_cases::request_revision_list::{
        RequestDiffRange, RequestRevisionFiles, RequestRevisionSelection, canonical_commit_oid,
        normalized_scope_path, selected_mode,
    },
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use scope_api_contract::{
    RequestComparisonMode, RequestFileDiffPageResponse, RequestRevisionListResponse,
    RequestRevisionResponse,
};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestRevision},
};
use scope_postgres::db::RepositoryReadPolicy;
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
pub(crate) struct RequestRevisionListRequest {
    pub(crate) comparison: Option<RequestComparisonMode>,
    pub(crate) revision: Option<String>,
    pub(crate) commit: Option<String>,
    pub(crate) files: Option<RequestRevisionFiles>,
}

pub(crate) async fn list_request_revisions(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Query(input): Query<RequestRevisionListRequest>,
    viewer: Viewer,
) -> Result<Json<RequestRevisionListResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, viewer.user_id()).await?;
    let repo = Arc::new(repo);
    let (request, _) =
        visible_request_change(&state, &repo.context, viewer.user_id(), &request_id).await?;
    let selection = RequestRevisionSelection {
        comparison: input.comparison,
        revision: input.revision,
        commit: input.commit,
        files: input.files.unwrap_or_default(),
    };
    let listed =
        crate::vcs::request_reads::list_revisions(&state, &repo, &request, selection).await?;
    let users = state
        .metadata
        .auth()
        .users_by_ids(
            listed
                .revisions
                .iter()
                .filter_map(|listed| listed.revision.actor_user_id.clone()),
        )
        .await?;
    let revisions = listed
        .revisions
        .into_iter()
        .map(|listed| {
            Ok(RequestRevisionResponse {
                id: listed.revision.id,
                position: listed.revision.position,
                base: crate::http::responses::request_base_response(listed.revision.base)?,
                base_version: listed.revision.base_version,
                actor: recorded_actor_response(listed.revision.actor_user_id.as_deref(), &users)?,
                old_head_oid: listed.old_head_oid,
                new_head_oid: listed.new_head_oid,
                commits: listed.commits,
                inspection: listed.inspection,
                created_at_unix: listed.revision.created_at_unix,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Json(RequestRevisionListResponse {
        comparison: listed.comparison,
        review_revision_id: listed.review_revision_id,
        revisions,
        has_earlier_revisions: listed.has_earlier_revisions,
    }))
}

pub(crate) async fn get_request_revision_commit_file_diff(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id, revision_id, commit_oid)): Path<(
        String,
        String,
        String,
        String,
        String,
    )>,
    Query(input): Query<RequestFileDiffRequest>,
    viewer: Viewer,
) -> Result<Json<ReviewFileDiffResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, viewer.user_id()).await?;
    let repo = Arc::new(repo);
    let (request, _) =
        visible_request_change(&state, &repo.context, viewer.user_id(), &request_id).await?;
    let revision = state
        .metadata
        .requests()
        .request_revision(&request.id, &revision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let commit_oid = canonical_commit_oid(commit_oid)?;
    let path = normalized_scope_path(&input.path)?;
    let diff = request_diff_file_response(
        &state,
        Arc::unwrap_or_clone(repo),
        &request,
        &revision,
        RequestDiffRange::Commit(commit_oid),
        path,
    )
    .await?;
    Ok(Json(formatted_file_diff(diff, input.format).await?))
}

async fn request_diff_file_response(
    state: &AppState,
    repo: RepositoryReadPolicy,
    request: &Request,
    revision: &RequestRevision,
    range: RequestDiffRange,
    path: ScopePath,
) -> Result<ReviewFileDiffResponse, ApiError> {
    crate::vcs::request_reads::diff_file(state, &repo, request, revision, range, &path).await
}

#[derive(Deserialize)]
pub(crate) struct RequestComparisonFileDiffRequest {
    pub(crate) path: String,
    pub(crate) comparison: Option<RequestComparisonMode>,
    pub(crate) format: Option<ReviewFileDiffFormat>,
}

pub(crate) async fn get_request_revision_file_diff(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id, revision_id)): Path<(String, String, String, String)>,
    Query(input): Query<RequestComparisonFileDiffRequest>,
    viewer: Viewer,
) -> Result<Json<ReviewFileDiffResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, viewer.user_id()).await?;
    let mode = selected_mode(input.comparison, false)?;
    let (request, _) =
        visible_request_change(&state, &repo.context, viewer.user_id(), &request_id).await?;
    let revision = state
        .metadata
        .requests()
        .request_revision(&request.id, &revision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let path = normalized_scope_path(&input.path)?;
    let diff = request_diff_file_response(
        &state,
        repo,
        &request,
        &revision,
        match mode {
            RequestComparisonMode::Push => RequestDiffRange::Push,
            RequestComparisonMode::Request | RequestComparisonMode::Commit => {
                RequestDiffRange::Request
            }
        },
        path,
    )
    .await?;
    Ok(Json(formatted_file_diff(diff, input.format).await?))
}

#[derive(Deserialize)]
pub(crate) struct RequestFileDiffPageRequest {
    pub(crate) comparison: Option<RequestComparisonMode>,
    pub(crate) commit: Option<String>,
    pub(crate) after: Option<String>,
}

pub(crate) async fn get_request_revision_file_diffs(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id, revision_id)): Path<(String, String, String, String)>,
    Query(input): Query<RequestFileDiffPageRequest>,
    viewer: Viewer,
) -> Result<Json<RequestFileDiffPageResponse>, ApiError> {
    let repo = read_policy(&state, &owner, &repo_name, viewer.user_id()).await?;
    let mode = selected_mode(input.comparison, input.commit.is_some())?;
    let (request, _) =
        visible_request_change(&state, &repo.context, viewer.user_id(), &request_id).await?;
    let revision = state
        .metadata
        .requests()
        .request_revision(&request.id, &revision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let range = match (input.commit, mode) {
        (Some(commit), _) => RequestDiffRange::Commit(canonical_commit_oid(commit)?),
        (None, RequestComparisonMode::Push) => RequestDiffRange::Push,
        (None, RequestComparisonMode::Request | RequestComparisonMode::Commit) => {
            RequestDiffRange::Request
        }
    };
    let after = input
        .after
        .as_deref()
        .map(normalized_scope_path)
        .transpose()?;
    crate::vcs::request_reads::diff_page(&state, &repo, (&request, &revision), range, after)
        .await
        .map(Json)
}
