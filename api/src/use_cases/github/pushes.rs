use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    auth::random_token,
    background_work::StopSignal,
    error::{ApiError, ErrorKind},
    github::{GitHubApp, GitHubPublishFailure, pull_requests::PullRequestCallError},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::github::{pull_requests::call_failure, review_imports::full_view_context},
};
use scope_domain::requests::main_publication_contains_merge;
use scope_domain::{
    github::connection::{GitHubConnection, PRIVATE_REQUESTS_WITHHELD_MESSAGE},
    requests::{
        GITHUB_MAIN_DIVERGED_MESSAGE, GitHubBranch, GitHubBranchDeletion,
        GitHubPullRequestsBasedOnBranch, GitHubPush, GitHubPushFailure, GitHubPushResult,
        GitHubPushState,
    },
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::{GitHubJobOutcome, GitHubPushStanding};
use std::{path::Path, time::Duration};
use tokio::sync::Mutex;

mod native;

pub(crate) const WORKERS: usize = 4;
const BATCH_SIZE: usize = 4;
const LEASE_SECS: u64 = 45 * 60;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
const INTERRUPTED_MESSAGE: &str = "Scope restarted during this push. It will be sent again.";

pub(in crate::use_cases) enum JobFailure {
    Retry(String),
    Conflict(String),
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
            None if error.kind == ErrorKind::Conflict => {
                Self::Conflict(error.into_public_message())
            }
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
        Err(JobFailure::Retry(error) | JobFailure::Conflict(error)) => {
            Some(GitHubJobOutcome::Failed {
                error,
                retry_at_unix,
            })
        }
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

pub(crate) struct Queue {
    active: Mutex<[Option<String>; WORKERS]>,
    pub(crate) shutdown_grace: Duration,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            shutdown_grace: SHUTDOWN_GRACE,
        }
    }
}

impl Queue {
    async fn claim(
        &self,
        state: &AppState,
        worker: usize,
        stop: &StopSignal,
        clock: impl Fn() -> Result<u64, ApiError>,
    ) -> Result<Option<(GitHubPush, String, u64)>, ApiError> {
        let mut active = self.active.lock().await;
        active[worker] = None;
        if stop.is_set() {
            return Ok(None);
        }
        let busy = active.iter().flatten().cloned().collect::<Vec<_>>();
        let claim_token =
            random_token("github_push_claim_", "failed to generate push claim token")?;
        let now_unix = clock()?;
        let lease_until_unix = now_unix.saturating_add(LEASE_SECS);
        let push = state
            .metadata
            .requests()
            .claim_due_github_pushes(&claim_token, now_unix, lease_until_unix, 1, &busy)
            .await?
            .pop();
        active[worker] = push.as_ref().map(|push| push.repo_id.clone());
        Ok(push.map(|push| (push, claim_token, now_unix)))
    }
}

pub(crate) async fn push_due_github_branches(
    state: &AppState,
    queue: &Queue,
    worker: usize,
    stop: &StopSignal,
    clock: impl Fn() -> Result<u64, ApiError>,
) -> Result<usize, ApiError> {
    for pushed in 0..BATCH_SIZE {
        let claimed = queue.claim(state, worker, stop, &clock).await?;
        let Some((push, claim_token, now_unix)) = claimed else {
            return Ok(pushed);
        };
        let interrupted = async {
            stop.clone().set().await;
            tokio::time::sleep(queue.shutdown_grace).await;
        };
        run_claimed_push(state, &push, &claim_token, now_unix, interrupted).await;
    }
    queue.active.lock().await[worker] = None;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubPushes)]);
    Ok(BATCH_SIZE)
}

async fn run_claimed_push(
    state: &AppState,
    push: &GitHubPush,
    claim_token: &str,
    now_unix: u64,
    interrupted: impl Future<Output = ()>,
) {
    let cancellation = ProcessCancellation::new();
    let sending = send(state, push, claim_token, now_unix, &cancellation);
    tokio::pin!(sending);
    let sent = tokio::select! {
        sent = &mut sending => sent,
        () = interrupted => {
            cancellation.cancel();
            sending.await
        }
    };
    let now_unix = unix_now().map_or(now_unix, |finished| finished.max(now_unix));
    let sent = match sent {
        Err(JobFailure::Retry(_) | JobFailure::Conflict(_) | JobFailure::GiveUp(_))
            if cancellation.is_cancelled() =>
        {
            Err(JobFailure::AwaitingGitHub {
                error: INTERRUPTED_MESSAGE.to_string(),
                recheck_at_unix: now_unix,
            })
        }
        sent => sent,
    };
    let (error, failure) = match sent {
        Ok(()) => (None, None),
        Err(JobFailure::Deferred | JobFailure::Stale) => return,
        Err(JobFailure::Retry(error) | JobFailure::Conflict(error)) => {
            (Some(error), Some(GitHubPushFailure::Retryable))
        }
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
    cancellation: &ProcessCancellation,
) -> Result<(), JobFailure> {
    let app = state.github.clone().ok_or_else(|| {
        JobFailure::GiveUp("GitHub is not configured on this server.".to_string())
    })?;
    let destination = &push.destination;
    let Some(target_oid) = push.target_oid.clone() else {
        ensure_current(state, push, claim_token, false).await?;
        let token = installation_token(&app, destination.installation_id).await?;
        wait_for_pull_requests_based_on(state, &app, push, claim_token, now_unix).await?;
        let remote = app
            .push_remote(&destination.github_full_name, &token)
            .stopped_by(cancellation);
        let git_ref = push.branch.git_ref();
        return crate::git::run_blocking(move || Ok(remote.delete(&git_ref)))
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
    let views = state
        .metadata
        .repositories()
        .current_repository_views(&push.repo_id)
        .await?;
    let carries_private_code = !views.is_anyone(views.full());
    ensure_current(state, push, claim_token, carries_private_code).await?;
    let github_full_name = if carries_private_code {
        let live = live_destination(state, push).await?;
        ensure_may_receive(&live, &push.branch, carries_private_code)?;
        live.github_full_name
    } else {
        destination.github_full_name.clone()
    };
    let token = installation_token(&app, destination.installation_id).await?;
    let remote = app
        .push_remote(&github_full_name, &token)
        .stopped_by(cancellation);
    let git_ref = push.branch.git_ref();
    let (check_state, check_push, check_claim) =
        (state.clone(), push.clone(), claim_token.to_string());
    let check = move || {
        crate::git::block_on(ensure_current(
            &check_state,
            &check_push,
            &check_claim,
            carries_private_code,
        ))
    };
    let Some((request, evaluation)) = tested else {
        return native::publish_main(
            state,
            (push, claim_token),
            &record,
            views.full(),
            remote,
            check,
        )
        .await;
    };
    let push_when_current = move |repo: &Path, oid: &str| {
        check()?;
        remote.push(repo, oid, &git_ref).map_err(JobFailure::Retry)
    };
    let tested = (&request, &evaluation);
    let target = (target_oid.as_str(), push_when_current);
    native::push_request(state, (push, claim_token), &record, tested, target).await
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

pub(super) async fn installation_token(
    app: &GitHubApp,
    installation_id: u64,
) -> Result<String, JobFailure> {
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
            let reason = RepoChangeReason::GitHubConnectionChanged;
            let changed = match full_view_context(state, &push.repo_id).await {
                Ok(repo) => AfterCommit::request_change(&incarnation, repo.views.full(), reason),
                Err(_) => AfterCommit::request_summary(&incarnation, reason),
            };
            state.after_commit([changed]);
        }
        (Ok(None), _) => {}
        (Err(error), _) => tracing::warn!(
            repo_id = push.repo_id,
            error = %error.operator_diagnostic(),
            "could not announce a GitHub push"
        ),
    }
}
