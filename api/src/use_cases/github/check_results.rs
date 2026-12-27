use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError, persistence::unix_now, repo_events::RepoChangeReason, state::AppState,
    use_cases::request_auto_merge,
};
use scope_domain::{
    github::connection::GitHubConnection,
    requests::{
        GITHUB_CHECK_MERGE_FRESHNESS_SECS, Request, RequestCheckEvaluation,
        RequestCheckEvaluationState, RequestChecksOutcome, request_checks_outcome,
    },
};
use scope_postgres::db::{AppliedGitHubCheckRead, GitHubCheckCommit};
use scope_product_analytics::ProductEvent;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const PENDING_REFRESH_SECS: u64 = 2 * 60;
const SETTLED_REFRESH_SECS: u64 = 10 * 60;
const RECONCILE_BATCH_SIZE: u64 = 20;
const EARLY_READ_WAIT: Duration = Duration::from_secs(5);

struct StartedRead {
    number: u64,
    started_at_unix: u64,
}

pub(crate) async fn refresh_checks_for_delivery(
    state: &AppState,
    github_repository_id: u64,
    commit_oid: &str,
) -> Result<(), ApiError> {
    let Some(connection) = state
        .metadata
        .repositories()
        .github_connection_for_github_repository(github_repository_id)
        .await?
    else {
        return Ok(());
    };
    if !state
        .metadata
        .requests()
        .github_commit_is_watched(&connection.repository_id, commit_oid)
        .await?
    {
        return Ok(());
    }
    refresh_commit_checks(state, &connection, commit_oid).await
}

fn asks_github(evaluation: &RequestCheckEvaluation) -> bool {
    evaluation.state == RequestCheckEvaluationState::Started && evaluation.asks_github()
}

pub(crate) fn confirm_github_checks_early(
    state: &AppState,
    request: &Request,
    evaluation: &RequestCheckEvaluation,
    connection: &GitHubConnection,
) {
    if !asks_github(evaluation) || !connection.is_connected() {
        return;
    }
    let Ok(turn) = state.check_confirmations.slot(request).try_lock_owned() else {
        return;
    };
    let (state, connection) = (state.clone(), connection.clone());
    let commit = check_commit(&connection, &evaluation.tested_oid);
    tokio::spawn(async move {
        let _turn = turn;
        if let Err(error) = read_old_commit_checks(&state, &connection, &commit).await {
            tracing::warn!(
                repo_id = commit.repo_id,
                commit_oid = commit.commit_oid,
                error = %error.operator_diagnostic(),
                "reading GitHub checks before a merge failed; the merge reads them itself"
            );
        }
    });
}

async fn read_old_commit_checks(
    state: &AppState,
    connection: &GitHubConnection,
    commit: &GitHubCheckCommit,
) -> Result<(), ApiError> {
    let app = state.github_app()?;
    let started_at_unix = unix_now()?;
    let Some(number) = state
        .metadata
        .requests()
        .start_old_github_check_read(
            commit,
            started_at_unix.saturating_sub(GITHUB_CHECK_MERGE_FRESHNESS_SECS),
        )
        .await?
    else {
        return Ok(());
    };
    let read = StartedRead {
        number,
        started_at_unix,
    };
    finish_check_read(state, app, connection, commit, read).await
}

pub(crate) async fn confirm_recent_github_checks(
    state: &AppState,
    request: &Request,
) -> Result<(), ApiError> {
    let Some(head_oid) = request.head_oid() else {
        return Ok(());
    };
    let Some(evaluation) = state
        .metadata
        .requests()
        .request_check_evaluation(&request.id, head_oid)
        .await?
        .filter(asks_github)
    else {
        return Ok(());
    };
    let Some(connection) = state
        .metadata
        .repositories()
        .github_connection(&request.repo_id)
        .await?
        .filter(GitHubConnection::is_connected)
    else {
        return Ok(());
    };
    let waiting_since = Instant::now();
    let turn = state.check_confirmations.slot(request);
    let _turn = turn.lock().await;
    let read_at = state
        .metadata
        .requests()
        .settled_github_check_read_started_at(&check_commit(&connection, &evaluation.tested_oid))
        .await?;
    let now_unix = unix_now()?;
    if read_at
        .is_some_and(|read_at| read_at.saturating_add(GITHUB_CHECK_MERGE_FRESHNESS_SECS) > now_unix)
    {
        return Ok(());
    }
    if waiting_since.elapsed() >= EARLY_READ_WAIT {
        return Err(unconfirmed(
            "GitHub did not answer the read this merge waited for".to_string(),
        ));
    }
    refresh_commit_checks(state, &connection, &evaluation.tested_oid)
        .await
        .map_err(|error| unconfirmed(error.into_operator_diagnostic()))
}

fn unconfirmed(diagnostic: String) -> ApiError {
    ApiError::upstream_unavailable(
        "Scope could not confirm this request's CI results with GitHub. Try again.",
        diagnostic,
    )
}

fn check_commit(connection: &GitHubConnection, commit_oid: &str) -> GitHubCheckCommit {
    GitHubCheckCommit {
        repo_id: connection.repository_id.clone(),
        github_repository_id: connection.github_repository_id,
        commit_oid: commit_oid.to_string(),
    }
}

pub(crate) async fn refresh_commit_checks(
    state: &AppState,
    connection: &GitHubConnection,
    commit_oid: &str,
) -> Result<(), ApiError> {
    let app = state.github_app()?;
    let commit = check_commit(connection, commit_oid);
    let started_at_unix = unix_now()?;
    let number = state
        .metadata
        .requests()
        .start_github_check_read(&commit)
        .await?;
    let read = StartedRead {
        number,
        started_at_unix,
    };
    finish_check_read(state, app, connection, &commit, read).await
}

async fn finish_check_read(
    state: &AppState,
    app: &crate::github::GitHubApp,
    connection: &GitHubConnection,
    commit: &GitHubCheckCommit,
    read: StartedRead,
) -> Result<(), ApiError> {
    let requests = state.metadata.requests();
    let commit_oid = commit.commit_oid.as_str();
    let runs = app
        .commit_check_runs(
            connection.installation_id,
            &connection.github_full_name,
            commit_oid,
        )
        .await?
        .ok_or_else(|| {
            ApiError::upstream_unavailable(
                "GitHub no longer lets Scope read this repository's CI results.",
                format!(
                    "GitHub refused to list check runs of {} for {}",
                    connection.github_full_name, connection.repository_id
                ),
            )
        })?;
    let Some(applied) = requests
        .apply_github_check_read(commit, read.number, read.started_at_unix, &runs)
        .await?
    else {
        return Ok(());
    };
    let announced = announce_check_read(state, connection, commit, applied).await;
    if announced.is_err() {
        state
            .after_commit_for_repo(&connection.repository_id, |incarnation| {
                [AfterCommit::request_summary(
                    incarnation,
                    RepoChangeReason::RequestChecksUpdated,
                )]
            })
            .await?;
    }
    announced
}

async fn announce_check_read(
    state: &AppState,
    connection: &GitHubConnection,
    commit: &GitHubCheckCommit,
    AppliedGitHubCheckRead { settled, changes }: AppliedGitHubCheckRead,
) -> Result<(), ApiError> {
    let requests = state.metadata.requests();
    let commit_oid = commit.commit_oid.as_str();
    for check in &settled {
        request_auto_merge::wake_waiting(state, &check.request_id).await;
    }
    if let Some(incarnation) = state
        .repository_incarnation(&connection.repository_id)
        .await?
    {
        if !settled.is_empty() {
            state.after_commit(settled.into_iter().map(|check| {
                AfterCommit::Analytics(ProductEvent::request_checks_settled(
                    incarnation.incarnation_id(),
                    &check.request_id,
                    check.outcome,
                    check.tests_check_commit,
                    check.elapsed_seconds,
                ))
            }));
        }
        if !requests
            .github_check_changes_shown(commit, &changes)
            .await?
        {
            return Ok(());
        }
        let associated = requests
            .requests_testing_github_commit(&connection.repository_id, commit_oid)
            .await?;
        if associated.is_empty() {
            let views = requests
                .views_that_tested_github_commit(&connection.repository_id, commit_oid)
                .await?;
            let reason = RepoChangeReason::RequestChecksUpdated;
            state.after_commit([match views.as_slice() {
                [view] => AfterCommit::request_change(&incarnation, view, reason),
                _ => AfterCommit::request_summary(&incarnation, reason),
            }]);
        }
        for request in associated {
            state.after_commit([AfterCommit::request_state(&incarnation, &request)]);
        }
    }
    Ok(())
}

pub(crate) async fn reconcile_github_checks_once(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let requests = state.metadata.requests();
    let candidates = requests
        .github_check_refresh_candidates(now_unix, RECONCILE_BATCH_SIZE)
        .await?;
    let mut examined = BTreeSet::new();
    let mut refreshed = 0;
    for candidate in candidates {
        let commit = &candidate.commit;
        if !examined.insert((commit.repo_id.clone(), commit.commit_oid.clone())) {
            continue;
        }
        if !requests
            .claim_github_check_refresh(
                commit,
                now_unix,
                now_unix.saturating_add(PENDING_REFRESH_SECS),
            )
            .await?
        {
            continue;
        }
        let connected =
            super::connected_github(state, &commit.repo_id, commit.github_repository_id);
        let Some(connection) = connected.await? else {
            continue;
        };
        match refresh_commit_checks(state, &connection, &commit.commit_oid).await {
            Ok(()) => refreshed += 1,
            Err(error) => {
                tracing::warn!(
                    repo_id = commit.repo_id,
                    commit_oid = commit.commit_oid,
                    error = %error.operator_diagnostic(),
                    "reading GitHub checks failed; the next pass tries again"
                );
                continue;
            }
        }
        if !any_checks_pending(state, commit).await? {
            requests
                .schedule_github_check_refresh(
                    commit,
                    now_unix.saturating_add(SETTLED_REFRESH_SECS),
                )
                .await?;
        }
    }
    Ok(refreshed)
}

async fn any_checks_pending(
    state: &AppState,
    commit: &GitHubCheckCommit,
) -> Result<bool, ApiError> {
    let requests = state.metadata.requests();
    let evaluations = requests
        .current_github_evaluations_testing(&commit.repo_id, &commit.commit_oid)
        .await?;
    let results = requests
        .request_check_results(&commit.repo_id, &evaluations)
        .await?;
    Ok(evaluations.iter().any(|evaluation| {
        request_checks_outcome(
            &evaluation.request_id,
            &evaluation.head_oid,
            Some(evaluation),
            &results,
        ) == RequestChecksOutcome::Pending
    }))
}
