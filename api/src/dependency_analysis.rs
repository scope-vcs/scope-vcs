mod analyzer;
mod cache;
mod projections;
mod request_diff;
mod snapshot;

pub(crate) use cache::DependencyGraphCache;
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
use std::time::{Duration, Instant};
use tracing::Instrument as _;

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

impl BackgroundWork {
    pub(crate) fn start_dependency_analysis(&mut self) {
        let stop = self.stopping();
        self.spawn_with_progress(
            BackgroundLoop {
                name: "dependency analysis",
                cadence: Cadence::AfterPass {
                    delay: POLL_INTERVAL,
                    wakeup: None,
                },
                readiness: Readiness::SchemaRequired,
            },
            BackfillSchedule::default(),
            move |state, mut backfill| {
                let stop = stop.clone();
                async move {
                    let result = analyze_until_idle(&state, &mut backfill, &stop).await;
                    (
                        backfill,
                        result.map_err(|error| ApiError::internal_message(format!("{error:#}"))),
                    )
                }
            },
        );
    }
}

async fn analyze_until_idle(
    state: &AppState,
    backfill: &mut BackfillSchedule,
    stop: &StopSignal,
) -> anyhow::Result<()> {
    while !stop.is_set() && process_next(state, backfill, stop).await? == PollOutcome::Worked {}
    Ok(())
}

#[derive(Clone, Default)]
struct BackfillSchedule {
    last_started: Option<Instant>,
    more_candidates: bool,
}

impl BackfillSchedule {
    fn is_due(&self, now: Instant) -> bool {
        self.more_candidates
            || self
                .last_started
                .is_none_or(|started| now.duration_since(started) >= BACKFILL_INTERVAL)
    }

    fn record(&mut self, started: Instant, enqueued: u64, batch_size: usize) {
        self.last_started = Some(started);
        self.more_candidates = enqueued >= batch_size as u64 && batch_size > 0;
    }
}

async fn process_next(
    state: &AppState,
    backfill: &mut BackfillSchedule,
    stop: &StopSignal,
) -> anyhow::Result<PollOutcome> {
    let metadata = &state.metadata;
    let now = unix_now()?;
    let started = Instant::now();
    if backfill.is_due(started) {
        let enqueued = metadata
            .jobs()
            .enqueue_dependency_analysis_backfill(
                DEPENDENCY_ANALYZER_VERSION,
                now,
                BACKFILL_BATCH_SIZE,
            )
            .await?;
        backfill.record(started, enqueued, BACKFILL_BATCH_SIZE);
    }
    if let Some(claim) = metadata
        .jobs()
        .claim_dependency_analysis(
            state.repo_events.origin_id(),
            DEPENDENCY_ANALYZER_VERSION,
            now,
            LEASE_SECONDS,
        )
        .await?
    {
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
        .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, now)
        .await?
    else {
        return Ok(PollOutcome::Idle);
    };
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
    if claim.native && !state.native_vcs_enabled {
        let (kind, now) = (DependencyFailureKind::Retryable, unix_now()?);
        metadata
            .jobs()
            .fail_dependency_analysis_claim(&claim, RETRYABLE_FAILURE, kind, now)
            .await?;
        return Ok(PollOutcome::Worked);
    }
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
    if claim.native && !state.native_vcs_enabled {
        return Ok(PollOutcome::Worked);
    }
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

#[cfg(test)]
pub(crate) async fn project_views_for_tests(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
) -> anyhow::Result<()> {
    let config = projections::projection_config(state, claim)
        .await?
        .ok_or_else(|| anyhow::anyhow!("dependency analysis claim is stale"))?;
    projections::run_view_projections(
        state,
        claim,
        &config,
        &ProcessCancellation::new(),
        unix_now()?,
    )
    .await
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
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn backfill_runs_at_startup_on_an_interval_and_while_candidates_remain() {
        let mut schedule = BackfillSchedule::default();
        let start = Instant::now();
        assert!(schedule.is_due(start));
        schedule.record(start, 0, 10);
        assert!(!schedule.is_due(start + Duration::from_secs(1)));
        assert!(schedule.is_due(start + BACKFILL_INTERVAL));
        schedule.record(start, 10, 10);
        assert!(schedule.is_due(start + Duration::from_secs(1)));
        schedule.record(start, 3, 10);
        assert!(!schedule.is_due(start + Duration::from_secs(1)));
    }

    #[test]
    fn deterministic_snapshot_and_oversized_graph_failures_are_terminal_and_never_expose_their_cause()
     {
        let deterministic = anyhow::Error::new(snapshot::DeterministicSnapshotError(
            "dependency snapshot exceeds 20000 files at /srv/scope/tmp".into(),
        ))
        .context("materializing dependency snapshot");
        assert_eq!(
            classify_failure(&deterministic),
            (DependencyFailureKind::Terminal, TERMINAL_FAILURE)
        );
        assert_eq!(
            classify_failure(&anyhow::anyhow!(
                "dependency analysis exceeded its total deadline"
            )),
            (DependencyFailureKind::Retryable, RETRYABLE_FAILURE)
        );
        assert_eq!(
            classify_failure(&anyhow::Error::from(PostgresError::resource_exhausted(
                "dependency graph exceeds 33554432 bytes"
            ))),
            (DependencyFailureKind::Terminal, TERMINAL_FAILURE)
        );
        assert_eq!(
            classify_failure(&anyhow::Error::from(PostgresError::unavailable(
                "database unavailable"
            ))),
            (DependencyFailureKind::Retryable, RETRYABLE_FAILURE)
        );
    }

    #[tokio::test]
    async fn cancellation_waits_for_analysis_cleanup() {
        let cancellation = ProcessCancellation::new();
        let task_cancellation = cancellation.clone();
        let cleaned_up = Arc::new(AtomicBool::new(false));
        let task_cleaned_up = cleaned_up.clone();
        let task = tokio::spawn(async move {
            task_cancellation.cancelled().await;
            tokio::task::yield_now().await;
            task_cleaned_up.store(true, Ordering::SeqCst);
            anyhow::bail!("analysis canceled")
        });

        tokio::time::timeout(Duration::from_secs(5), cancel_analysis(&cancellation, task))
            .await
            .unwrap();
        assert!(cleaned_up.load(Ordering::SeqCst));
    }
}
