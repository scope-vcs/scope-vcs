use super::{
    extract::{ActorJson, WithBody},
    responses::{git_oid_response, optional_git_oid_response},
};
use crate::{
    after_commit::AfterCommit, auth::Viewer, error::ApiError, persistence::unix_now,
    state::AppState, use_cases::request_checks,
};
use axum::{
    Json,
    extract::{Path, State},
};
use scope_api_contract::{
    ApproveRequestChecksRequest, RequestCheckResponse, RequestCheckRunResponse,
    RequestChecksResponse, RequestGitHubPullRequestResponse, RequestGitHubPullRequestState,
    RequestGitHubPushResponse, RequestGitHubPushState, RequestMergeabilityResponse,
    RequestReviewBotResponse,
};
use scope_domain::{
    github::connection::GitHubRepositoryVisibility,
    github::workflow_jobs::github_run_visible,
    repository::access::RepositoryAccess,
    requests::{
        AuthorRecord, GitHubBranch, GitHubPullRequest, GitHubPullRequestStatus,
        GitHubPullRequestStatusState, GitHubPushStatus, RequestCheck, RequestCheckEvaluationState,
        RequestCheckResults, RequestCheckReviewer, RequestViewer, request_actor_role,
        request_checks_message, request_mergeability,
    },
};
use scope_postgres::db::GitHubWorkflowRunReference;
use scope_product_analytics::{ProductEvent, RequestAudienceCategory, RequestChecksApproval};
use std::collections::HashMap;

pub(crate) async fn get_request_checks(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    viewer: Viewer,
) -> Result<Json<RequestChecksResponse>, ApiError> {
    let snapshot =
        super::request_state::load(&state, viewer.user_id(), &owner, &repo_name, &request_id)
            .await?;
    snapshot_response(
        &state,
        &snapshot,
        super::request_state::viewer(&snapshot),
        unix_now()?,
    )
    .map(Json)
}

pub(crate) async fn approve_request_checks(
    State(state): State<AppState>,
    WithBody(actor, Json(input)): ActorJson<ApproveRequestChecksRequest>,
) -> Result<Json<RequestChecksResponse>, ApiError> {
    let repo = &actor.repo;
    RequestCheckReviewer::for_actor(&repo.access, &repo.views).ok_or_else(|| {
        ApiError::forbidden(RequestCheckReviewer::refusal(&repo.access, &repo.views))
    })?;
    let mutation = request_checks::approve(
        &state,
        &repo.record,
        &actor.request,
        &actor.user.id,
        input.expected_head_oid.as_str(),
    )
    .await?;
    request_checks::publish_request_checks_change(&state, &repo.incarnation(), &mutation).await;
    let snapshot = actor.snapshot(&state).await?;
    let author_merged_count = match snapshot.author_record {
        Some(AuthorRecord::History(history)) => history.merged,
        Some(AuthorRecord::FirstRequest) | None => 0,
    };
    let audience = if &actor.request.view == repo.views.full() {
        RequestAudienceCategory::Full
    } else if repo.views.anyone() == Some(&actor.request.view) {
        RequestAudienceCategory::Public
    } else {
        RequestAudienceCategory::Custom
    };
    state.after_commit([AfterCommit::Analytics(
        ProductEvent::request_checks_approved(RequestChecksApproval {
            actor_user_id: &actor.user.id,
            repository_id: repo.incarnation().incarnation_id(),
            request_id: &actor.request.id,
            audience,
            actor_role: request_actor_role(repo.access.clone()),
            wait_seconds: mutation.approval_wait_secs.unwrap_or(0),
            author_merged_count,
            changes_github_workflows: mutation.evaluation.changes_github_workflows.unwrap_or(true),
            changes_build_scripts: mutation.evaluation.changes_build_scripts.unwrap_or(true),
            conflicted_on_approval: mutation.evaluation.state
                == RequestCheckEvaluationState::ConfigurationError,
        }),
    )]);
    snapshot_response(
        &state,
        &snapshot,
        super::request_state::viewer(&snapshot),
        unix_now()?,
    )
    .map(Json)
}

pub(crate) fn snapshot_response(
    state: &AppState,
    snapshot: &scope_postgres::db::RequestStateSnapshot,
    viewer: RequestViewer<'_>,
    now_unix: u64,
) -> Result<RequestChecksResponse, ApiError> {
    let request = &snapshot.request;
    let views = &snapshot.repository.views;
    let current_main_oid = snapshot.current_main_oid.clone();
    let access = viewer.access.clone();
    let evaluation = &snapshot.evaluation;
    let results = &snapshot.results;
    let outcome = snapshot.checks_outcome();
    let decision = request_mergeability(
        request,
        &snapshot.view_mains,
        &viewer,
        views,
        outcome,
        snapshot.reviews_outcome(),
        snapshot.repository.record.lifecycle_state,
    );
    let mergeability = RequestMergeabilityResponse {
        status: decision.status.into(),
        current_main_oid: current_main_oid.map(git_oid_response).transpose()?,
        request_head_oid: optional_git_oid_response(request.head_oid())?,
        reason: decision.reason.map(str::to_string),
    };
    let github_connection = &snapshot.github_connection;
    let private_request_on_public_github = views.anyone() != Some(&request.view)
        && github_connection.as_ref().is_some_and(|connection| {
            connection.is_connected()
                && connection.visibility != GitHubRepositoryVisibility::Private
        });
    let github_pull_request = snapshot
        .github_pull_request
        .as_ref()
        .and_then(GitHubPullRequest::status)
        .map(|status| github_pull_request_response(status, &access));
    let review_bots = review_bot_responses(snapshot);
    let review_bots_enforced = snapshot.bot_reviews.enforced();
    let Some(evaluation) = evaluation else {
        return Ok(RequestChecksResponse {
            request_id: request.id.clone(),
            head_oid: optional_git_oid_response(request.head_oid())?,
            state: None,
            outcome: outcome.into(),
            message: None,
            checks: Vec::new(),
            can_approve: false,
            github_push: None,
            github_pull_request,
            review_bots,
            review_bots_enforced,
            changes_github_workflows: false,
            changes_build_scripts: false,
            private_request_on_public_github,
            mergeability,
        });
    };
    let can_approve =
        evaluation.awaits_approval() && RequestCheckReviewer::may_review(&access, views);
    let latest_push = &snapshot.github_push;
    let github_push = GitHubPushStatus::for_evaluation(evaluation, latest_push.as_ref())
        .map(|status| github_push_response(&request.id, status, access.clone()));
    let changes_github_workflows = RequestCheckReviewer::may_review(&access, views)
        && evaluation.asks_github()
        && evaluation.changes_github_workflows.unwrap_or(true);
    let changes_build_scripts = RequestCheckReviewer::may_review(&access, views)
        && evaluation.asks_github()
        && evaluation.changes_build_scripts.unwrap_or(true);
    let matching_connection = github_connection.as_ref().filter(|connection| {
        connection.is_connected()
            && evaluation.github_repository_id == Some(connection.github_repository_id)
    });
    let github_checks_visible = match matching_connection {
        Some(connection) => github_run_visible(&access, views, connection.visibility, true),
        None => access.ensure_run_reader(views).is_ok(),
    };
    let check_runs = if github_checks_visible && state.github.is_some() {
        &snapshot.github_runs
    } else {
        &HashMap::new()
    };
    let checks = if github_checks_visible {
        evaluation
            .checks
            .iter()
            .map(|check| check_response(check, &evaluation.tested_oid, results, check_runs))
            .collect()
    } else {
        Vec::new()
    };
    Ok(RequestChecksResponse {
        request_id: request.id.clone(),
        head_oid: optional_git_oid_response(request.head_oid())?,
        state: Some(evaluation.state.into()),
        outcome: outcome.into(),
        message: request_checks_message(evaluation, results, latest_push.as_ref(), now_unix),
        checks,
        can_approve,
        github_push,
        github_pull_request,
        review_bots,
        review_bots_enforced,
        changes_github_workflows,
        changes_build_scripts,
        private_request_on_public_github,
        mergeability,
    })
}

fn review_bot_responses(
    snapshot: &scope_postgres::db::RequestStateSnapshot,
) -> Vec<RequestReviewBotResponse> {
    let request = &snapshot.request;
    let Some(head_oid) = request.head_oid() else {
        return Vec::new();
    };
    if &request.view != snapshot.repository.views.full() {
        return Vec::new();
    }
    snapshot
        .bot_reviews
        .bots
        .iter()
        .map(|bot| RequestReviewBotResponse {
            login: bot.login.as_str().to_string(),
            required: bot.required,
            state: snapshot.bot_reviews.state_of(bot, head_oid).into(),
        })
        .collect()
}

fn github_pull_request_response(
    status: GitHubPullRequestStatus,
    access: &RepositoryAccess,
) -> RequestGitHubPullRequestResponse {
    RequestGitHubPullRequestResponse {
        state: match status.state {
            GitHubPullRequestStatusState::Opening => RequestGitHubPullRequestState::Opening,
            GitHubPullRequestStatusState::Open => RequestGitHubPullRequestState::Open,
            GitHubPullRequestStatusState::Closed => RequestGitHubPullRequestState::Closed,
            GitHubPullRequestStatusState::ClosedOnGitHub => {
                RequestGitHubPullRequestState::ClosedOnGitHub
            }
            GitHubPullRequestStatusState::Merged => RequestGitHubPullRequestState::Merged,
            GitHubPullRequestStatusState::Failed => RequestGitHubPullRequestState::Failed,
        },
        number: status.number,
        url: status.url,
        error: status.error.filter(|_| access.is_maintainer()),
    }
}

fn github_push_response(
    request_id: &str,
    status: GitHubPushStatus,
    access: RepositoryAccess,
) -> RequestGitHubPushResponse {
    let (state, error) = match status {
        GitHubPushStatus::AwaitingApproval => (RequestGitHubPushState::AwaitingApproval, None),
        GitHubPushStatus::Sending { last_error } => (RequestGitHubPushState::Sending, last_error),
        GitHubPushStatus::Sent => (RequestGitHubPushState::Sent, None),
        GitHubPushStatus::Failed { error } => (RequestGitHubPushState::Failed, Some(error)),
    };
    RequestGitHubPushResponse {
        state,
        branch: GitHubBranch::Request(request_id.to_string()).name(),
        error: error.filter(|_| access.is_maintainer()),
    }
}

fn check_response(
    check: &RequestCheck,
    tested_oid: &str,
    results: &RequestCheckResults,
    check_runs: &HashMap<u64, GitHubWorkflowRunReference>,
) -> RequestCheckResponse {
    let run = results.github.latest(tested_oid, &check.name);
    RequestCheckResponse {
        name: check.name.clone(),
        status: run.map(|run| run.status.into()),
        conclusion: run.and_then(|run| run.conclusion.map(Into::into)),
        details_url: run.and_then(|run| run.details_url.clone()),
        run: run.and_then(|run| {
            let workflow_run = check_runs.get(&run.check_suite_id?)?;
            Some(RequestCheckRunResponse {
                run_id: workflow_run.github_run_id.to_string(),
                workflow_name: workflow_run.workflow_name.clone(),
                job_id: run.github_check_run_id.to_string(),
            })
        }),
    }
}
