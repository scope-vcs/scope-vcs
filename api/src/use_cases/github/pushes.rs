use crate::after_commit::{AfterCommit, Wakeup};
use crate::background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness};
use crate::git::command::git_is_ancestor;
use crate::{
    auth::tokens::random_token,
    error::ApiError,
    git::request_refs::with_request_revision_store_repo,
    github::{GitHubApp, GitHubPublishFailure, pull_requests::PullRequestCallError},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{github::pull_requests::call_failure, view_check_commits::with_check_commit},
};
use scope_domain::requests::main_publication_contains_merge;
use scope_domain::{
    github::connection::{GitHubConnection, PRIVATE_REQUESTS_WITHHELD_MESSAGE},
    repository::VcsBackend,
    requests::{
        GITHUB_MAIN_DIVERGED_MESSAGE, GitHubBranch, GitHubBranchDeletion,
        GitHubPullRequestsBasedOnBranch, GitHubPush, GitHubPushFailure, GitHubPushResult,
        GitHubPushState,
    },
};
use scope_postgres::db::{GitHubJobOutcome, GitHubPushStanding};
use std::path::Path;
use std::time::Duration;

mod native;

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const BATCH_SIZE: usize = 4;
const LEASE_SECS: u64 = 45 * 60;

pub(in crate::use_cases) enum JobFailure {
    Retry(String),
    RateLimited { error: String, reset_at_unix: u64 },
    AwaitingGitHub { error: String, recheck_at_unix: u64 },
    GiveUp(String),
    Deferred,
    Stale,
}

impl From<ApiError> for JobFailure {
    fn from(error: ApiError) -> Self {
        match error.retry_at_unix() {
            Some(reset_at_unix) => Self::RateLimited {
                error: error.into_public_message(),
                reset_at_unix,
            },
            None => Self::Retry(error.into_public_message()),
        }
    }
}

impl From<scope_postgres::error::PostgresError> for JobFailure {
    fn from(error: scope_postgres::error::PostgresError) -> Self {
        ApiError::from(error).into()
    }
}

pub(in crate::use_cases) fn job_outcome<T>(
    result: Result<T, JobFailure>,
    retry_at_unix: Option<u64>,
) -> Option<GitHubJobOutcome<T>> {
    match result {
        Ok(value) => Some(GitHubJobOutcome::Succeeded(value)),
        Err(JobFailure::Retry(error)) => Some(GitHubJobOutcome::Failed {
            error,
            retry_at_unix,
        }),
        Err(JobFailure::RateLimited {
            error,
            reset_at_unix,
        }) => Some(GitHubJobOutcome::RateLimited {
            error,
            reset_at_unix,
        }),
        Err(JobFailure::AwaitingGitHub {
            error,
            recheck_at_unix,
        }) => Some(GitHubJobOutcome::AwaitingGitHub {
            error,
            recheck_at_unix,
        }),
        Err(JobFailure::GiveUp(error)) => Some(GitHubJobOutcome::Failed {
            error,
            retry_at_unix: None,
        }),
        Err(JobFailure::Deferred | JobFailure::Stale) => None,
    }
}

pub(crate) async fn push_due_github_branches(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let requests = state.metadata.requests();
    let mut claimed = 0;
    while claimed < BATCH_SIZE {
        let claim_token =
            random_token("github_push_claim_", "failed to generate push claim token")?;
        let Some(push) = requests
            .claim_due_github_pushes(
                &claim_token,
                now_unix,
                now_unix.saturating_add(LEASE_SECS),
                1,
            )
            .await?
            .pop()
        else {
            break;
        };
        claimed += 1;
        run_claimed_push(state, &push, &claim_token, now_unix).await;
    }
    Ok(claimed)
}

pub(crate) async fn run_claimed_push(
    state: &AppState,
    push: &GitHubPush,
    claim_token: &str,
    now_unix: u64,
) {
    let sent = send(state, push, claim_token, now_unix).await;
    let now_unix = unix_now().map_or(now_unix, |finished| finished.max(now_unix));
    let (error, failure) = match sent {
        Ok(()) => (None, None),
        Err(JobFailure::Deferred | JobFailure::Stale) => return,
        Err(JobFailure::Retry(error)) => (Some(error), Some(GitHubPushFailure::Retryable)),
        Err(
            JobFailure::RateLimited {
                error,
                reset_at_unix,
            }
            | JobFailure::AwaitingGitHub {
                error,
                recheck_at_unix: reset_at_unix,
            },
        ) => (
            Some(error),
            Some(GitHubPushFailure::RateLimited { reset_at_unix }),
        ),
        Err(JobFailure::GiveUp(error)) => (Some(error), Some(GitHubPushFailure::Permanent)),
    };
    let result = match (error, failure) {
        (Some(error), Some(failure)) => {
            tracing::warn!(
                push_id = push.id,
                branch = push.branch.name(),
                attempts = push.attempts,
                %error,
                "sending a branch to GitHub failed"
            );
            GitHubPushResult::failed(push, error, failure, now_unix)
        }
        _ => GitHubPushResult::Succeeded,
    };
    match state
        .metadata
        .requests()
        .finish_github_push(&push.id, claim_token, result, now_unix)
        .await
    {
        Ok(Some(finished)) => {
            if finished.state == GitHubPushState::Succeeded {
                state.after_commit([AfterCommit::Wake(Wakeup::GitHubPullRequests)]);
            }
            publish_push_change(state, push).await
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(
            push_id = push.id,
            error = %error,
            "could not record a GitHub push; its claim will lapse"
        ),
    }
}

async fn ensure_current(
    state: &AppState,
    push: &GitHubPush,
    claim_token: &str,
    carries_private_code: bool,
) -> Result<(), JobFailure> {
    let requests = state.metadata.requests();
    match requests.github_push_standing(&push.id, claim_token).await? {
        GitHubPushStanding::Current => {}
        GitHubPushStanding::Superseded => {
            requests
                .drop_superseded_github_push(&push.id, claim_token)
                .await?;
            return Err(JobFailure::Stale);
        }
        GitHubPushStanding::Lost => return Err(JobFailure::Stale),
    }
    if push.target_oid.is_none() {
        return Ok(());
    }
    let connection = state
        .metadata
        .repositories()
        .github_connection(&push.repo_id)
        .await?
        .filter(|connection| push.destination.is_connected_through(connection))
        .ok_or_else(|| {
            JobFailure::GiveUp(
                "This repository is no longer connected to that GitHub repository. Reconnect it in repository settings."
                    .to_string(),
            )
        })?;
    ensure_may_receive(&connection, &push.branch, carries_private_code)
}

fn ensure_may_receive(
    connection: &GitHubConnection,
    branch: &GitHubBranch,
    carries_private_code: bool,
) -> Result<(), JobFailure> {
    if *branch == GitHubBranch::Main {
        return match connection.main_publication_refusal() {
            Some(refusal) => Err(JobFailure::GiveUp(refusal.to_string())),
            None => Ok(()),
        };
    }
    if carries_private_code && !connection.may_receive_private_requests() {
        return Err(JobFailure::GiveUp(
            PRIVATE_REQUESTS_WITHHELD_MESSAGE.to_string(),
        ));
    }
    Ok(())
}

pub(crate) async fn refresh_github_visibility(
    state: &AppState,
    connection: &GitHubConnection,
) -> Result<Option<GitHubConnection>, ApiError> {
    let Some(repository) = state
        .github_app()?
        .repository(connection.installation_id, connection.github_repository_id)
        .await?
    else {
        return Ok(None);
    };
    let mut refreshed = GitHubConnection {
        github_full_name: repository.full_name,
        ..connection.clone()
    };
    if refreshed.apply_visibility(repository.private)
        && let Some(incarnation) = state
            .metadata
            .repositories()
            .apply_github_repository_visibility(connection.github_repository_id, repository.private)
            .await?
    {
        state.after_commit([AfterCommit::request_summary(
            &incarnation,
            RepoChangeReason::GitHubConnectionChanged,
        )]);
    }
    Ok(Some(refreshed))
}

async fn send(
    state: &AppState,
    push: &GitHubPush,
    claim_token: &str,
    now_unix: u64,
) -> Result<(), JobFailure> {
    let app = state.github.clone().ok_or_else(|| {
        JobFailure::GiveUp("GitHub is not configured on this server.".to_string())
    })?;
    let destination = &push.destination;
    let Some(target_oid) = push.target_oid.clone() else {
        ensure_current(state, push, claim_token, false).await?;
        let token = installation_token(&app, destination.installation_id).await?;
        wait_for_pull_requests_based_on(state, &app, push, claim_token, now_unix).await?;
        let remote = app.push_remote(&destination.github_full_name, &token);
        let git_ref = push.branch.git_ref();
        return crate::git::blocking::run(move || Ok(remote.delete(&git_ref)))
            .await?
            .map_err(JobFailure::Retry);
    };
    let requests = state.metadata.requests();
    let gone = || JobFailure::GiveUp("Scope no longer has this revision.".to_string());
    let tested = match &push.branch {
        GitHubBranch::Request(request_id) => {
            let request = requests.request_by_id(request_id).await?.ok_or_else(gone)?;
            let evaluation = requests
                .request_check_evaluation_testing(&request.id, &target_oid)
                .await?
                .ok_or_else(gone)?;
            Some((request, evaluation))
        }
        GitHubBranch::Main => None,
    };
    let record = state
        .metadata
        .repositories()
        .repository_record(&push.repo_id)
        .await?
        .ok_or_else(gone)?;
    let native = record.vcs_backend == VcsBackend::Native;
    let views = state
        .metadata
        .repositories()
        .current_repository_views(&push.repo_id)
        .await?;
    let tested_view = match &tested {
        Some((request, evaluation)) if !native => {
            evaluation.tested_code_view(&views, request.view.clone())
        }
        _ => views.full().clone(),
    };
    let carries_private_code = !views.is_anyone(&tested_view);
    ensure_current(state, push, claim_token, carries_private_code).await?;
    let github_full_name = if carries_private_code {
        let live = live_destination(state, push).await?;
        ensure_may_receive(&live, &push.branch, carries_private_code)?;
        live.github_full_name
    } else {
        destination.github_full_name.clone()
    };
    let token = installation_token(&app, destination.installation_id).await?;
    let remote = app.push_remote(&github_full_name, &token);
    let git_ref = push.branch.git_ref();
    let incarnation = record.incarnation();
    let (check_state, check_push, check_claim) =
        (state.clone(), push.clone(), claim_token.to_string());
    let expected_oid = target_oid.clone();
    let owned_by_scope = push.branch.owned_by_scope();
    let push_when_current = move |repo: &Path, oid: &str| {
        crate::git::blocking::block_on(ensure_current(
            &check_state,
            &check_push,
            &check_claim,
            carries_private_code,
        ))
        .and_then(|()| {
            if owned_by_scope {
                remote.push(repo, oid, &git_ref).map_err(JobFailure::Retry)
            } else {
                remote.publish(repo, oid, &git_ref).map_err(publish_failure)
            }
        })
    };
    let Some((request, evaluation)) = tested else {
        if native {
            return native::publish_main(state, (push, claim_token), &record, push_when_current)
                .await;
        }
        let Some(head) = state
            .metadata
            .repositories()
            .repository_content_source(&incarnation)
            .await?
        else {
            return Err(gone());
        };
        if push.branch == GitHubBranch::Main && head.head_oid != expected_oid {
            requests
                .drop_stale_github_push(&push.id, claim_token)
                .await?;
            return Err(JobFailure::Stale);
        }
        let repo = state
            .repository_engine
            .materialize_repository(state, &incarnation, &head)
            .await?;
        let target = expected_oid.clone();
        let repo = crate::git::blocking::run(move || {
            Ok(push_when_current(repo.as_ref(), &expected_oid).map(|()| repo))
        })
        .await??;
        return release_merges_in_main(state, push, async |merged: Vec<String>| {
            let contained = crate::git::blocking::run(move || {
                let mut contained = Vec::new();
                for oid in merged {
                    let action = "find the merges a published main contains";
                    if git_is_ancestor(repo.as_ref(), &oid, &target, action)? {
                        contained.push(oid);
                    }
                }
                Ok(contained)
            });
            Ok(contained.await?)
        })
        .await;
    };
    if native {
        let tested = (&request, &evaluation);
        let target = (expected_oid.as_str(), push_when_current);
        return native::push_request(state, (push, claim_token), &record, tested, target).await;
    }
    let revision = requests
        .request_revision_with_head(&request.id, &evaluation.head_oid)
        .await?
        .ok_or_else(gone)?;
    let oid = expected_oid.clone();
    match &evaluation.check_commit_base {
        Some(base) => {
            Box::pin(with_check_commit(
                state,
                &incarnation,
                &request,
                &revision,
                base,
                &expected_oid,
                move |repo: &Path| push_when_current(repo, &oid),
            ))
            .await?
        }
        None => {
            with_request_revision_store_repo(
                state,
                &incarnation,
                &request,
                &revision,
                move |repo, _| Ok(push_when_current(repo, &oid)),
            )
            .await?
        }
    }
}

async fn release_merges_in_main(
    state: &AppState,
    push: &GitHubPush,
    published: impl AsyncFnOnce(Vec<String>) -> Result<Vec<String>, JobFailure>,
) -> Result<(), JobFailure> {
    let requests = state.metadata.requests();
    let github_repository_id = push.destination.github_repository_id;
    let retained = requests
        .terminal_requests_with_pushed_branches(&push.repo_id, github_repository_id)
        .await?;
    let merged = retained
        .iter()
        .filter_map(|request| request.lifecycle().merged_main_oid.clone())
        .collect::<Vec<_>>();
    if merged.is_empty() {
        return Ok(());
    }
    let published = published(merged).await?;
    let contains = |oid: &str| Ok::<_, JobFailure>(published.iter().any(|main| main == oid));
    let released = retained
        .iter()
        .filter(|request| main_publication_contains_merge(request, contains).unwrap_or(false))
        .map(|request| request.id.clone())
        .collect::<Vec<_>>();
    if !released.is_empty() {
        requests
            .release_published_merges(&push.repo_id, &released, unix_now()?)
            .await?;
    }
    Ok(())
}

async fn wait_for_pull_requests_based_on(
    state: &AppState,
    app: &GitHubApp,
    push: &GitHubPush,
    claim_token: &str,
    now_unix: u64,
) -> Result<(), JobFailure> {
    let destination = &push.destination;
    let based_on_branch = match app
        .open_pull_requests_based_on(
            destination.installation_id,
            &destination.github_full_name,
            &push.branch.name(),
        )
        .await
    {
        Ok(based_on_branch) => based_on_branch,
        Err(PullRequestCallError::PermissionMissing) => {
            GitHubPullRequestsBasedOnBranch::PermissionMissing
        }
        Err(PullRequestCallError::Forbidden) => GitHubPullRequestsBasedOnBranch::Refused,
        Err(error) => return Err(call_failure(error)),
    };
    match based_on_branch.branch_deletion(destination) {
        GitHubBranchDeletion::Delete => Ok(()),
        GitHubBranchDeletion::Wait { requests, reason } => {
            let now_unix = unix_now()?.max(now_unix);
            let store = state.metadata.requests();
            store
                .recompute_github_pull_request_intents(&push.repo_id, requests, now_unix)
                .await?;
            store
                .defer_github_branch_deletion(&push.id, claim_token, reason, now_unix)
                .await?;
            state.after_commit([AfterCommit::Wake(Wakeup::GitHubPullRequests)]);
            Err(JobFailure::Deferred)
        }
    }
}

async fn live_destination(
    state: &AppState,
    push: &GitHubPush,
) -> Result<GitHubConnection, JobFailure> {
    let unreachable = || {
        let error = "The Scope GitHub App can no longer reach this GitHub repository.".to_string();
        if push.branch.owned_by_scope() {
            JobFailure::Retry(error)
        } else {
            JobFailure::GiveUp(error)
        }
    };
    let connection = state
        .metadata
        .repositories()
        .github_connection(&push.repo_id)
        .await?
        .filter(|connection| push.destination.is_connected_through(connection))
        .ok_or_else(unreachable)?;
    refresh_github_visibility(state, &connection)
        .await?
        .ok_or_else(unreachable)
}

fn publish_failure(failure: GitHubPublishFailure) -> JobFailure {
    match failure {
        GitHubPublishFailure::Diverged => {
            JobFailure::GiveUp(GITHUB_MAIN_DIVERGED_MESSAGE.to_string())
        }
        GitHubPublishFailure::Refused(error) => JobFailure::GiveUp(error),
        GitHubPublishFailure::Failed(error) => JobFailure::Retry(error),
    }
}

async fn installation_token(app: &GitHubApp, installation_id: u64) -> Result<String, JobFailure> {
    app.installation_token(installation_id)
        .await?
        .ok_or_else(|| {
            JobFailure::GiveUp(
                "The Scope GitHub App is no longer installed for this repository.".to_string(),
            )
        })
}

async fn publish_push_change(state: &AppState, push: &GitHubPush) {
    match (
        state.repository_incarnation(&push.repo_id).await,
        &push.branch,
    ) {
        (Ok(Some(incarnation)), GitHubBranch::Request(request_id)) => {
            state
                .after_commit_request_state(&incarnation, request_id)
                .await;
        }
        (Ok(Some(incarnation)), GitHubBranch::Main) => {
            state.after_commit([AfterCommit::request_summary(
                &incarnation,
                RepoChangeReason::GitHubConnectionChanged,
            )]);
        }
        (Ok(None), _) => {}
        (Err(error), _) => tracing::warn!(
            repo_id = push.repo_id,
            error = %error.operator_diagnostic(),
            "could not announce a GitHub push"
        ),
    }
}

impl BackgroundWork {
    pub(crate) fn start_github_pushes(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "GitHub push pass",
                cadence: Cadence::AfterPass {
                    delay: POLL_INTERVAL,
                    wakeup: Some(Wakeup::GitHubPushes),
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { push_due_github_branches(&state, unix_now()?).await },
        );
    }
}
