use super::extract::{RepoPath, RequestPath, ScopeUser, UserJson, WithBody};
use crate::{
    after_commit::AfterCommit, auth::random_token, error::ApiError, persistence::unix_now,
    repo_events::RepoChangeReason, state::AppState, vcs,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use scope_api_contract::{
    CreateVisibilityRequest, DecideVisibilityRequest, VisibilityPathChange, VisibilityPreview,
    VisibilityRequestListResponse, VisibilityRequestResponse, VisibilityRequestSummary,
    VisibilityReviewPolicy,
};
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigFileRule, RepoConfigFiles, repo_config_fingerprint},
    repository::VcsBackend,
};
use scope_postgres::db::{
    RepositoryReadPolicy, VisibilityDecision, VisibilityProposal, VisibilityRequest,
};
use sha2::{Digest, Sha256};

async fn policy(
    state: &AppState,
    owner: &str,
    name: &str,
    user_id: &str,
) -> Result<RepositoryReadPolicy, ApiError> {
    let policy = state
        .metadata
        .repositories()
        .repository_read_policy(owner, name, Some(user_id))
        .await?
        .ok_or_else(|| ApiError::not_found("repository not found"))?;
    policy.context.ensure_member()?;
    if !policy.context.reads_full_view() {
        return Err(ApiError::forbidden("full view required"));
    }
    if policy.context.record.vcs_backend != VcsBackend::Native {
        return Err(ApiError::conflict(
            "Visibility requests require a native repository.",
        ));
    }
    Ok(policy)
}

fn candidate(
    policy: &RepositoryReadPolicy,
    files: RepoConfigFiles,
) -> Result<vcs::NativeRepo, ApiError> {
    let config = RepoConfig {
        files,
        ..policy.repo_config.clone()
    };
    config.validate().map_err(ApiError::bad_request)?;
    Ok(vcs::NativeRepo::from_record(
        &policy.context.record,
        config,
        policy.context.views.full(),
    ))
}

#[derive(serde::Deserialize)]
pub(crate) struct VisibilityQuery {
    id: Option<String>,
    before: Option<String>,
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Path((owner, name)): RepoPath,
    Query(query): Query<VisibilityQuery>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<VisibilityRequestListResponse>, ApiError> {
    let policy = policy(&state, &owner, &name, &user.id).await?;
    let store = state.metadata.repositories();
    let repo = policy.context.incarnation();
    let mut result = VisibilityRequestListResponse {
        requests: Vec::new(),
        detail: None,
        next_before: None,
    };
    if let Some(id) = query.id {
        result.detail = store
            .visibility_request(&repo, &user.id, &id)
            .await?
            .map(response);
    } else {
        let mut rows = store
            .visibility_summaries(&repo, &user.id, query.before.as_deref())
            .await?;
        if rows.len() > 50 {
            rows.truncate(50);
            result.next_before = rows.last().map(|row| row.id.clone());
        }
        result.requests = rows
            .into_iter()
            .map(|row| VisibilityRequestSummary {
                id: row.id,
                author: row.author,
                reason: row.proposal,
                created_at_unix: row.created_at_unix,
                status: status(row.approved),
                decided_by: row.decided_by,
                decided_at_unix: row.decided_at_unix,
                stale: row.stale,
            })
            .collect();
    }
    Ok(Json(result))
}

pub(crate) async fn review_policy(
    State(state): State<AppState>,
    Path((owner, name)): RepoPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<VisibilityReviewPolicy>, ApiError> {
    let read = policy(&state, &owner, &name, &user.id).await?;
    Ok(Json(VisibilityReviewPolicy {
        require_independent_review: state
            .metadata
            .repositories()
            .visibility_review_required(&read.context)
            .await?,
    }))
}

pub(crate) async fn set_review_policy(
    State(state): State<AppState>,
    Path((owner, name)): RepoPath,
    WithBody(ScopeUser(user), Json(input)): UserJson<VisibilityReviewPolicy>,
) -> Result<Json<VisibilityReviewPolicy>, ApiError> {
    let read = policy(&state, &owner, &name, &user.id).await?;
    let repo = read.context.incarnation();
    state
        .metadata
        .repositories()
        .set_visibility_review(&repo, &user.id, input.require_independent_review)
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &repo,
        RepoChangeReason::MetadataUpdated,
    )]);
    Ok(Json(input))
}

async fn prepare(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    input: CreateVisibilityRequest,
) -> Result<VisibilityProposal, ApiError> {
    if input.config_hash
        != repo_config_fingerprint(&policy.repo_config).map_err(ApiError::internal)?
    {
        return Err(ApiError::conflict(
            "Visibility rules changed. Refresh the configuration and review your edits.",
        ));
    }
    let reason = input.reason.trim();
    if reason.is_empty() || reason.chars().count() > 1000 {
        return Err(ApiError::bad_request(
            "A reason between 1 and 1000 characters is required.",
        ));
    }
    let after = RepoConfigFiles {
        default: input.files.default.into(),
        rules: input
            .files
            .rules
            .into_iter()
            .map(|rule| RepoConfigFileRule {
                path: rule.path,
                zone: rule.zone.into(),
            })
            .collect(),
    };
    if after == policy.repo_config.files {
        return Err(ApiError::bad_request("Visibility rules are unchanged."));
    }
    let repo = candidate(policy, after.clone())?;
    let changes = vcs::visibility_changes(state, &repo).await?;
    Ok(VisibilityProposal {
        reason: reason.to_owned(),
        views: policy.context.views.clone(),
        before: policy.repo_config.files.clone(),
        after,
        changes,
    })
}

fn preview_id(
    read: &RepositoryReadPolicy,
    user_id: &str,
    proposal: &VisibilityProposal,
) -> Result<String, ApiError> {
    let record = &read.context.record;
    let identity = serde_json::to_vec(&(
        &record.incarnation_id,
        record.change_version,
        user_id,
        &proposal.before,
        &proposal.after,
        &proposal.changes,
    ))
    .map_err(ApiError::internal)?;
    Ok(hex::encode(Sha256::digest(identity)))
}

pub(crate) async fn preview(
    State(state): State<AppState>,
    Path((owner, name)): RepoPath,
    WithBody(ScopeUser(user), Json(input)): UserJson<CreateVisibilityRequest>,
) -> Result<Json<VisibilityPreview>, ApiError> {
    let read = policy(&state, &owner, &name, &user.id).await?;
    let proposal = prepare(&state, &read, input).await?;
    let required = state
        .metadata
        .repositories()
        .visibility_review_required(&read.context)
        .await?;
    Ok(Json(VisibilityPreview {
        preview_id: preview_id(&read, &user.id, &proposal)?,
        require_independent_review: required,
        can_publish: read.context.access.can_change_file_visibility && !required,
        changes: path_changes(&proposal),
        before: proposal.before.into(),
        after: proposal.after.into(),
    }))
}

#[derive(serde::Deserialize)]
pub(crate) struct ProposalQuery {
    expected_preview: Option<String>,
}

pub(crate) async fn propose(
    State(state): State<AppState>,
    Path((owner, name)): RepoPath,
    Query(query): Query<ProposalQuery>,
    WithBody(ScopeUser(user), Json(input)): UserJson<CreateVisibilityRequest>,
) -> Result<Json<VisibilityRequestResponse>, ApiError> {
    let policy = policy(&state, &owner, &name, &user.id).await?;
    let proposal = prepare(&state, &policy, input).await?;
    let required = state
        .metadata
        .repositories()
        .visibility_review_required(&policy.context)
        .await?;
    if let Some(expected) = query.expected_preview {
        if required || !policy.context.access.can_change_file_visibility {
            return Err(ApiError::forbidden(
                "Direct publication unavailable. Open a visibility request for another reviewer.",
            ));
        }
        if expected != preview_id(&policy, &user.id, &proposal)? {
            return Err(ApiError::conflict(
                "Visibility preview changed. Preview again before publishing.",
            ));
        }
    }
    let id = random_token("vis_", "failed to generate visibility request id")?;
    let now = unix_now()?;
    let (id, now) = state
        .metadata
        .repositories()
        .propose_visibility(&policy.context, &user.id, &id, now, &proposal)
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &policy.context.incarnation(),
        RepoChangeReason::MetadataUpdated,
    )]);
    Ok(Json(response(VisibilityRequest {
        id,
        proposal,
        author: user.handle,
        created_at_unix: now,
        approved: None,
        decided_by: None,
        decided_at_unix: None,
        stale: false,
        needs_another_reviewer: required,
    })))
}

pub(crate) async fn decide(
    State(state): State<AppState>,
    Path((owner, name, id)): RequestPath,
    WithBody(ScopeUser(user), Json(input)): UserJson<DecideVisibilityRequest>,
) -> Result<Json<VisibilityRequestResponse>, ApiError> {
    let policy = policy(&state, &owner, &name, &user.id).await?;
    if !policy.context.access.can_change_file_visibility {
        return Err(ApiError::forbidden(
            "permission to change file visibility required",
        ));
    }
    let incarnation = policy.context.incarnation();
    let lock = vcs::repo_rebuild_lock(incarnation.repository_id());
    let guard = lock.lock_owned().await;
    let mut request = state
        .metadata
        .repositories()
        .visibility_request(&incarnation, &user.id, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("visibility request not found"))?;
    if let Some(approved) = request.approved {
        if approved != input.approve {
            return Err(ApiError::conflict("visibility request already decided"));
        }
        return Ok(Json(response(request)));
    }
    if input.approve && request.needs_another_reviewer {
        return Err(ApiError::forbidden(
            "This repository requires approval from another authorized user.",
        ));
    }
    tokio::spawn(async move {
        let _rebuilding = guard;
        let now = unix_now()?;
        let decision = VisibilityDecision {
            request_id: &id,
            repo: &incarnation,
            reviewer_id: &user.id,
            now,
        };
        if input.approve {
            if request.stale {
                return Err(ApiError::conflict(
                    "Repository changed. Review a new visibility request before approving.",
                ));
            }
            let repo = candidate(&policy, request.proposal.after.clone())?;
            vcs::apply_visibility(&state, &repo, &request.proposal.changes, &decision).await?;
        } else {
            state
                .metadata
                .repositories()
                .decline_visibility(&decision)
                .await?;
            state.after_commit([AfterCommit::request_summary(
                &incarnation,
                RepoChangeReason::MetadataUpdated,
            )]);
        }
        request.approved = Some(input.approve);
        request.decided_at_unix = Some(now);
        request.decided_by = Some(user.handle);
        request.stale = false;
        Ok(Json(response(request)))
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("visibility decision failed: {error}")))?
}

fn status(approved: Option<bool>) -> String {
    match approved {
        None => "open",
        Some(true) => "approved",
        Some(false) => "declined",
    }
    .into()
}

fn path_changes(proposal: &VisibilityProposal) -> Vec<VisibilityPathChange> {
    let views = &proposal.views;
    proposal
        .changes
        .iter()
        .map(|change| {
            let difference = |a, b| {
                if change.history_only {
                    return Vec::new();
                }
                views
                    .views_in_mask(views.exposed_views_mask(a, b))
                    .into_iter()
                    .map(|id| views.display_name(id).to_owned())
                    .collect()
            };
            VisibilityPathChange {
                path: change.path.as_str().to_owned(),
                gained: difference(&change.after, &change.before),
                lost: difference(&change.before, &change.after),
                before_zone: change.before.clone().into(),
                after_zone: change.after.clone().into(),
                history_only: change.history_only,
            }
        })
        .collect()
}

fn response(request: VisibilityRequest) -> VisibilityRequestResponse {
    let proposal = request.proposal;
    let changes = path_changes(&proposal);
    VisibilityRequestResponse {
        needs_another_reviewer: request.approved.is_none() && request.needs_another_reviewer,
        id: request.id,
        reason: proposal.reason,
        author: request.author,
        created_at_unix: request.created_at_unix,
        status: status(request.approved),
        decided_by: request.decided_by,
        decided_at_unix: request.decided_at_unix,
        before: proposal.before.into(),
        after: proposal.after.into(),
        changes,
        stale: request.stale,
    }
}
