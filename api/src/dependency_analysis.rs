mod analyzer;
mod cache;
mod projections;
mod request_diff;
mod snapshot;

pub(crate) use cache::DependencyCache;
pub(crate) use request_diff::{
    RequestDependencyDiff, cached_dependency_graph, request_dependency_diff,
};

use crate::{
    after_commit::AfterCommit,
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness, StopSignal},
    error::ApiError,
    state::AppState,
};
use scope_domain::{
    dependency_analysis::DEPENDENCY_ANALYZER_VERSION, dependency_graph::DependencyGraph,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::{
    db::{DependencyAnalysisClaim, DependencyCompletion, DependencyFailureKind},
    error::{PostgresError, PostgresErrorKind},
};
use scope_service_runtime::unix_now;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tracing::Instrument as _;

const WORKERS: usize = 2;
const LEASE_SECONDS: u64 = 60;
const HEARTBEAT: Duration = Duration::from_secs(5);
const ANALYSIS_TIMEOUT: Duration = Duration::from_secs(300);
const BACKFILL_INTERVAL: Duration = Duration::from_secs(5 * 60);
const BACKFILL_BATCH_SIZE: usize = 10;
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const RETRYABLE_FAILURE: &str = "Dependency check could not finish. It will retry automatically.";
const TERMINAL_FAILURE: &str =
    "Dependency check cannot analyze this commit. It runs again when the repository changes.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum PollOutcome {
    Idle,
    Worked,
    Shutdown,
}

#[derive(Default)]
struct Queue {
    active: Mutex<[Option<String>; WORKERS]>,
    next_backfill: Mutex<Option<Instant>>,
}

impl BackgroundWork {
    pub(crate) fn start_dependency_analysis(&mut self) {
        let queue = Arc::new(Queue::default());
        for worker in 0..WORKERS {
            let stop = self.stopping();
            let queue = queue.clone();
            self.spawn(
                BackgroundLoop {
                    name: "dependency analysis",
                    cadence: Cadence::AfterPass {
                        delay: POLL_INTERVAL,
                        wakeup: None,
                    },
                    readiness: Readiness::SchemaRequired,
                },
                move |state| {
                    let stop = stop.clone();
                    let queue = queue.clone();
                    async move {
                        analyze_until_idle(&state, &queue, worker, &stop)
                            .await
                            .map_err(|error| ApiError::internal_message(format!("{error:#}")))
                    }
                },
            );
        }
    }
}

async fn analyze_until_idle(
    state: &AppState,
    queue: &Queue,
    worker: usize,
    stop: &StopSignal,
) -> anyhow::Result<()> {
    while !stop.is_set() && process_next(state, queue, worker, stop).await? == PollOutcome::Worked {
    }
    Ok(())
}

impl Queue {
    async fn backfill_if_due(&self, state: &AppState) -> anyhow::Result<()> {
        let Ok(mut next) = self.next_backfill.try_lock() else {
            return Ok(());
        };
        let started = Instant::now();
        if next.is_some_and(|due| started < due) {
            return Ok(());
        }
        let enqueued = state
            .metadata
            .jobs()
            .enqueue_dependency_analysis_backfill(
                DEPENDENCY_ANALYZER_VERSION,
                unix_now()?,
                BACKFILL_BATCH_SIZE,
            )
            .await?;
        *next = (enqueued < BACKFILL_BATCH_SIZE as u64).then_some(started + BACKFILL_INTERVAL);
        Ok(())
    }
}

async fn process_next(
    state: &AppState,
    queue: &Queue,
    worker: usize,
    stop: &StopSignal,
) -> anyhow::Result<PollOutcome> {
    queue.active.lock().await[worker] = None;
    if stop.is_set() {
        return Ok(PollOutcome::Shutdown);
    }
    queue.backfill_if_due(state).await?;
    let mut active = queue.active.lock().await;
    if stop.is_set() {
        return Ok(PollOutcome::Shutdown);
    }
    let metadata = &state.metadata;
    let now = unix_now()?;
    let busy = active.iter().flatten().cloned().collect::<Vec<_>>();
    if let Some(claim) = metadata
        .jobs()
        .claim_dependency_analysis(
            state.repo_events.origin_id(),
            DEPENDENCY_ANALYZER_VERSION,
            now,
            LEASE_SECONDS,
            &busy,
        )
        .await?
    {
        active[worker] = Some(claim.incarnation.repository_id().to_owned());
        drop(active);
        let span = tracing::info_span!(
            parent: None,
            "job.dependency_analysis",
            otel.kind = "consumer",
            scope.job.kind = "dependency_analysis",
            scope.job.id = %claim.lease_generation,
        );
        claim.queued_trace.link(&span);
        return analyze_claimed(state, claim, stop.clone())
            .instrument(span)
            .await;
    }
    let Some(claim) = metadata
        .jobs()
        .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, now, &busy)
        .await?
    else {
        return Ok(PollOutcome::Idle);
    };
    active[worker] = Some(claim.incarnation.repository_id().to_owned());
    drop(active);
    let span = tracing::info_span!(
        parent: None,
        "job.dependency_view_projections",
        otel.kind = "consumer",
        scope.job.kind = "dependency_view_projections",
    );
    claim.queued_trace.link(&span);
    let mut stop = stop.clone();
    project_views(state, &claim, &mut stop)
        .instrument(span)
        .await
}

async fn analyze_claimed(
    state: &AppState,
    claim: DependencyAnalysisClaim,
    mut stop: StopSignal,
) -> anyhow::Result<PollOutcome> {
    let metadata = &state.metadata;
    if claim.reusable_graph {
        let completed = metadata
            .jobs()
            .complete_reused_dependency_analysis_claim(&claim, unix_now()?)
            .await?;
        if completed == DependencyCompletion::Completed {
            publish_change(state, &claim);
            return project_views(state, &claim, &mut stop).await;
        }
        return Ok(PollOutcome::Worked);
    }
    let task_claim = claim.clone();
    let task_state = state.clone();
    let cancellation = ProcessCancellation::new();
    let task_cancellation = cancellation.clone();
    let mut task = tokio::spawn(
        async move { analyze(&task_state, &task_claim, task_cancellation).await }.in_current_span(),
    );
    let deadline = tokio::time::sleep(ANALYSIS_TIMEOUT);
    tokio::pin!(deadline);
    let mut interval = tokio::time::interval(HEARTBEAT);
    interval.tick().await;
    let result = loop {
        tokio::select! {
            result = &mut task => {
                break result.map_err(anyhow::Error::from).and_then(|result| result);
            }
            _ = interval.tick() => {
                let now = unix_now()?;
                let renewed = match metadata.jobs().renew_dependency_analysis_claim(&claim, now, LEASE_SECONDS).await {
                    Ok(renewed) => renewed,
                    Err(error) => { cancel_analysis(&cancellation, task).await; return Err(error.into()); }
                };
                if !renewed {
                    cancel_analysis(&cancellation, task).await;
                    tracing::debug!(repo_id = claim.incarnation.repository_id(), "dependency analysis claim superseded");
                    return Ok(PollOutcome::Worked);
                }
            }
            _ = &mut deadline => {
                cancel_analysis(&cancellation, task).await;
                break Err(anyhow::anyhow!("dependency analysis exceeded its total deadline"));
            }
            () = stop.set() => {
                cancel_analysis(&cancellation, task).await;
                return Ok(PollOutcome::Shutdown);
            }
        }
    };
    let completion = match result {
        Ok(graph) => metadata
            .jobs()
            .complete_dependency_analysis_claim(&claim, graph, unix_now()?)
            .await
            .map_err(anyhow::Error::from),
        Err(error) => Err(error),
    };
    let changed = match completion {
        Ok(completed) => completed == DependencyCompletion::Completed,
        Err(error) => {
            tracing::warn!(repo_id = claim.incarnation.repository_id(), %error, "dependency analysis failed");
            let (failure_kind, public_error) = classify_failure(&error);
            metadata
                .jobs()
                .fail_dependency_analysis_claim(&claim, public_error, failure_kind, unix_now()?)
                .await?
        }
    };
    if !changed {
        return Ok(PollOutcome::Worked);
    }
    publish_change(state, &claim);
    project_views(state, &claim, &mut stop).await
}

async fn project_views(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    stop: &mut StopSignal,
) -> anyhow::Result<PollOutcome> {
    let Some(config) = projections::projection_config(state, claim).await? else {
        return Ok(PollOutcome::Worked);
    };
    let cancellation = ProcessCancellation::new();
    let run = projections::run_view_projections(state, claim, &config, &cancellation, unix_now()?);
    let result = tokio::select! {
        result = tokio::time::timeout(ANALYSIS_TIMEOUT, run) => result,
        () = stop.set() => {
            cancellation.cancel();
            return Ok(PollOutcome::Shutdown);
        }
    };
    cancellation.cancel();
    match result {
        Ok(Ok(())) => publish_change(state, claim),
        Ok(Err(error)) => {
            tracing::warn!(repo_id = claim.incarnation.repository_id(), %error, "dependency view projections failed");
        }
        Err(_) => {
            tracing::warn!(
                repo_id = claim.incarnation.repository_id(),
                "dependency view projections exceeded their total deadline"
            );
        }
    }
    Ok(PollOutcome::Worked)
}

fn classify_failure(error: &anyhow::Error) -> (DependencyFailureKind, &'static str) {
    if error.chain().any(|cause| {
        cause.is::<snapshot::DeterministicSnapshotError>()
            || cause
                .downcast_ref::<PostgresError>()
                .is_some_and(|error| error.kind == PostgresErrorKind::ResourceExhausted)
    }) {
        (DependencyFailureKind::Terminal, TERMINAL_FAILURE)
    } else {
        (DependencyFailureKind::Retryable, RETRYABLE_FAILURE)
    }
}

async fn cancel_analysis(
    cancellation: &ProcessCancellation,
    task: tokio::task::JoinHandle<anyhow::Result<DependencyGraph>>,
) {
    cancellation.cancel();
    if let Err(error) = task.await {
        tracing::warn!(%error, "dependency analysis task failed while cancelling");
    }
}

async fn analyze(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    cancellation: ProcessCancellation,
) -> anyhow::Result<DependencyGraph> {
    let snapshot = snapshot::materialize(state, claim, cancellation.clone()).await?;
    let commit_oid = claim.head_oid.clone();
    tokio::task::spawn_blocking(move || {
        analyzer::analyze_snapshot(&snapshot, &commit_oid, &cancellation)
    })
    .await?
}

#[cfg(test)]
pub(crate) async fn analyze_claim_for_tests(
    state: &AppState,
    claim: DependencyAnalysisClaim,
) -> anyhow::Result<()> {
    let (_running, stop) = StopSignal::channel();
    analyze_claimed(state, claim, stop).await?;
    Ok(())
}

fn publish_change(state: &AppState, claim: &DependencyAnalysisClaim) {
    state.after_commit([AfterCommit::dependencies_changed(
        &claim.incarnation,
        claim.change_version,
    )]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_pending_backfill_does_not_block_the_other_worker_from_polling() {
        let state = AppState::test_state();
        let (_running, stop) = StopSignal::channel();
        let queue = Queue::default();
        let mut first = std::pin::pin!(process_next(&state, &queue, 0, &stop));
        assert!(futures_util::poll!(first.as_mut()).is_pending());

        let other = tokio::time::timeout(
            Duration::from_secs(5),
            process_next(&state, &queue, 1, &stop),
        )
        .await
        .expect("second worker blocked on the pending backfill")
        .unwrap();
        assert!(matches!(other, PollOutcome::Idle));
    }
}
