use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError,
    github::webhook::{GitHubWebhookEvent, confirmed_installation_change},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::github::{
        check_results, main_sync, pull_requests, pushes, review_bot_statuses, review_imports,
        workflow_jobs, workflow_runs,
    },
};
use futures_util::{StreamExt, stream};
use scope_domain::github::webhook_delivery::{
    GitHubWebhookDeliveryFailure, GitHubWebhookDeliveryFinish,
};
use scope_postgres::db::GitHubWebhookDelivery;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{sync::OnceCell, time::sleep};

const BATCH_SIZE: u64 = 10;
const CONCURRENT_DELIVERIES: usize = 6;
const BURST_GATHERING_TIME: Duration = Duration::from_millis(500);
pub(crate) const MAX_DELIVERIES_PER_PASS: usize = 100;
const LEASE_SECS: u64 = 5 * 60;
const LEASE_RESERVE_SECS: u64 = 2 * 60;

pub(crate) async fn accept_github_delivery(
    state: &AppState,
    delivery_id: &str,
    event: &str,
    payload: &[u8],
    now_unix: u64,
) -> Result<(), ApiError> {
    if GitHubWebhookEvent::parse(event, payload)? == GitHubWebhookEvent::Ignored {
        return Ok(());
    }
    state
        .metadata
        .repositories()
        .queue_github_webhook_delivery(delivery_id, event, payload, now_unix)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubWebhookDeliveries)]);
    Ok(())
}

pub(crate) async fn process_and_gather_github_deliveries(state: &AppState) -> Result<(), ApiError> {
    let gathered = sleep(BURST_GATHERING_TIME);
    if process_due_github_deliveries(state, unix_now).await? > 1 {
        gathered.await;
    }
    Ok(())
}

pub(crate) async fn process_due_github_deliveries(
    state: &AppState,
    clock: impl Fn() -> Result<u64, ApiError> + Sync,
) -> Result<usize, ApiError> {
    let repositories = state.metadata.repositories();
    let mut processed = 0;
    while processed < MAX_DELIVERIES_PER_PASS {
        let claimed_at_unix = clock()?;
        let lease_until_unix = claimed_at_unix.saturating_add(LEASE_SECS);
        let batch = repositories
            .claim_due_github_webhook_deliveries(
                claimed_at_unix,
                lease_until_unix,
                BATCH_SIZE.min((MAX_DELIVERIES_PER_PASS - processed) as u64),
            )
            .await?;
        if batch.is_empty() {
            return Ok(processed);
        }
        let claimed = batch.len();
        let shared = SharedWork::default();
        let (repositories, shared, clock) = (&repositories, &shared, &clock);
        let finished = stream::iter(batch.into_iter().enumerate())
            .map(|(position, delivery)| async move {
                let now_unix = clock()?;
                let lease_nearly_spent =
                    now_unix.saturating_add(LEASE_RESERVE_SECS) > lease_until_unix;
                let postponed = position > 0 && lease_nearly_spent;
                let finish = if postponed {
                    GitHubWebhookDeliveryFinish::RetryUncountedAt(now_unix)
                } else {
                    let result = process(state, &delivery, shared, now_unix).await;
                    finish_for(&delivery, result, clock()?)
                };
                repositories
                    .finish_github_webhook_delivery(&delivery, finish)
                    .await?;
                Ok::<_, ApiError>(usize::from(!postponed))
            })
            .buffer_unordered(CONCURRENT_DELIVERIES)
            .collect::<Vec<_>>()
            .await;
        let mut handled = 0;
        for finished in finished {
            handled += finished?;
        }
        processed += handled;
        if handled == claimed && claimed < BATCH_SIZE as usize {
            return Ok(processed);
        }
    }
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubWebhookDeliveries)]);
    Ok(processed)
}

fn finish_for(
    delivery: &GitHubWebhookDelivery,
    result: Result<(), ApiError>,
    now_unix: u64,
) -> GitHubWebhookDeliveryFinish {
    let Err(error) = result else {
        return GitHubWebhookDeliveryFinish::Done;
    };
    let failure = match error.retry_at_unix() {
        Some(reset_at_unix) => GitHubWebhookDeliveryFailure::RateLimited { reset_at_unix },
        None => GitHubWebhookDeliveryFailure::Failed,
    };
    let finish = GitHubWebhookDeliveryFinish::after_failure(delivery.attempts, failure, now_unix);
    tracing::warn!(
        delivery_id = delivery.delivery_id,
        event = delivery.event,
        attempts = delivery.attempts,
        gives_up = finish == GitHubWebhookDeliveryFinish::GaveUp,
        error = %error.operator_diagnostic(),
        "processing a GitHub delivery failed"
    );
    finish
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum GitHubRead {
    WorkflowRun {
        github_repository_id: u64,
        run_id: u64,
    },
    Checks {
        github_repository_id: u64,
        commit_oid: String,
    },
    Job {
        github_repository_id: u64,
        job_id: u64,
    },
}

type ReadAnswer = Arc<OnceCell<Result<(), ApiError>>>;

#[derive(Default)]
struct SharedWork {
    reads_since_claim: Mutex<BTreeMap<GitHubRead, ReadAnswer>>,
    one_change_at_a_time: tokio::sync::Mutex<()>,
}

impl SharedWork {
    async fn read_once(
        &self,
        state: &AppState,
        read: GitHubRead,
        now_unix: u64,
    ) -> Result<(), ApiError> {
        let answer = {
            let mut reads = self
                .reads_since_claim
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            Arc::clone(reads.entry(read.clone()).or_default())
        };
        answer
            .get_or_init(|| perform(state, &read, now_unix))
            .await
            .clone()
    }
}

async fn process(
    state: &AppState,
    delivery: &GitHubWebhookDelivery,
    shared: &SharedWork,
    now_unix: u64,
) -> Result<(), ApiError> {
    let reads = match GitHubWebhookEvent::parse(&delivery.event, &delivery.payload)? {
        GitHubWebhookEvent::ChecksChanged {
            github_repository_id,
            commit_oid,
            workflow_run_id,
        } => workflow_run_id
            .map(|run_id| GitHubRead::WorkflowRun {
                github_repository_id,
                run_id,
            })
            .into_iter()
            .chain([GitHubRead::Checks {
                github_repository_id,
                commit_oid,
            }])
            .collect(),
        GitHubWebhookEvent::WorkflowJobChanged {
            github_repository_id,
            job_id,
        } => vec![GitHubRead::Job {
            github_repository_id,
            job_id,
        }],
        event @ (GitHubWebhookEvent::InstallationChanged { .. }
        | GitHubWebhookEvent::RepositoryVisibilityChanged { .. }
        | GitHubWebhookEvent::MainPushed { .. }
        | GitHubWebhookEvent::ReviewActivity(_)
        | GitHubWebhookEvent::PullRequestChanged { .. }
        | GitHubWebhookEvent::ReviewStateCommented { .. }
        | GitHubWebhookEvent::Ignored) => {
            let _turn = shared.one_change_at_a_time.lock().await;
            return apply(state, event).await;
        }
    };
    for read in reads {
        shared.read_once(state, read, now_unix).await?;
    }
    Ok(())
}

async fn perform(state: &AppState, read: &GitHubRead, now_unix: u64) -> Result<(), ApiError> {
    match read {
        GitHubRead::WorkflowRun {
            github_repository_id,
            run_id,
        } => {
            workflow_runs::refresh_workflow_run_for_delivery(
                state,
                *github_repository_id,
                *run_id,
                now_unix,
            )
            .await
        }
        GitHubRead::Checks {
            github_repository_id,
            commit_oid,
        } => {
            check_results::refresh_checks_for_delivery(state, *github_repository_id, commit_oid)
                .await
        }
        GitHubRead::Job {
            github_repository_id,
            job_id,
        } => workflow_jobs::refresh_job_for_delivery(state, *github_repository_id, *job_id).await,
    }
}

async fn apply(state: &AppState, event: GitHubWebhookEvent) -> Result<(), ApiError> {
    match event {
        GitHubWebhookEvent::InstallationChanged {
            installation_id,
            change,
        } => {
            let app = state.github_app()?;
            let changed = state
                .metadata
                .repositories()
                .apply_github_installation_change(installation_id, unix_now()?, async || {
                    confirmed_installation_change(app, installation_id, &change).await
                })
                .await?;
            state.after_commit(changed.iter().map(|incarnation| {
                AfterCommit::request_summary(incarnation, RepoChangeReason::GitHubConnectionChanged)
            }));
        }
        GitHubWebhookEvent::RepositoryVisibilityChanged {
            github_repository_id,
        } => {
            if let Some(connection) = state
                .metadata
                .repositories()
                .github_connection_for_github_repository(github_repository_id)
                .await?
                && pushes::refresh_github_visibility(state, &connection)
                    .await?
                    .is_none()
            {
                tracing::warn!(
                    github_repository_id,
                    "the Scope GitHub App no longer lists a connected repository"
                );
            }
        }
        GitHubWebhookEvent::MainPushed {
            github_repository_id,
        } => {
            main_sync::request_github_main_sync(state, github_repository_id).await?;
        }
        GitHubWebhookEvent::ReviewActivity(delivery) => {
            review_bot_statuses::note_review_bot_activity(
                state,
                delivery.github_repository_id,
                delivery.pull_number,
            )
            .await?;
            review_imports::queue_github_review_delivery(state, delivery, unix_now()?).await?;
        }
        GitHubWebhookEvent::ReviewStateCommented {
            github_repository_id,
            number,
        } => {
            review_bot_statuses::note_review_bot_activity(state, github_repository_id, number)
                .await?;
        }
        GitHubWebhookEvent::PullRequestChanged {
            github_repository_id,
            request_id,
        } => {
            pull_requests::note_github_pull_request_delivery(
                state,
                github_repository_id,
                &request_id,
            )
            .await?;
        }
        GitHubWebhookEvent::ChecksChanged { .. }
        | GitHubWebhookEvent::WorkflowJobChanged { .. }
        | GitHubWebhookEvent::Ignored => {}
    }
    Ok(())
}
