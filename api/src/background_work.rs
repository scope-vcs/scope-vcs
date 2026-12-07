use crate::{after_commit::Wakeup, error::ApiError, runtime_role::RuntimeRole, state::AppState};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
    time::{Interval, MissedTickBehavior},
};

pub(crate) struct BackgroundWakeups([Notify; Wakeup::ALL.len()]);

impl Default for BackgroundWakeups {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Notify::new()))
    }
}

impl BackgroundWakeups {
    pub(crate) fn get(&self, wakeup: Wakeup) -> &Notify {
        &self.0[wakeup as usize]
    }

    fn wake_named(&self, name: &str) {
        match Wakeup::from_name(name) {
            Some(wakeup) => self.get(wakeup).notify_one(),
            None => self.wake_all(),
        }
    }

    fn wake_all(&self) {
        for notify in &self.0 {
            notify.notify_one();
        }
    }
}

pub(crate) enum Cadence {
    AfterPass {
        delay: Duration,
        wakeup: Option<Wakeup>,
    },
    Fixed {
        period: Duration,
        missed_ticks: MissedTickBehavior,
    },
}

pub(crate) enum Readiness {
    SchemaRequired,
    Ungated,
}

pub(crate) struct BackgroundLoop {
    pub(crate) name: &'static str,
    pub(crate) cadence: Cadence,
    pub(crate) readiness: Readiness,
}

#[derive(Clone)]
pub(crate) struct StopSignal(watch::Receiver<bool>);

impl StopSignal {
    pub(crate) fn is_set(&self) -> bool {
        *self.0.borrow()
    }

    pub(crate) async fn set(&mut self) {
        drop(self.0.wait_for(|stopped| *stopped).await);
    }
}

#[cfg(test)]
impl StopSignal {
    pub(crate) fn channel() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }
}

pub struct BackgroundWork {
    state: AppState,
    stop: watch::Sender<bool>,
    tasks: Vec<(&'static str, JoinHandle<()>)>,
}

impl AppState {
    pub fn start_background_work(&self) -> BackgroundWork {
        let mut work = BackgroundWork::new(self);
        if self.runtime_role.serves_api() {
            work.start_auth_invalidations();
        }
        work.start_repository_cache_pruning();
        if self.runtime_role == RuntimeRole::Worker {
            work.start_worker_wakeups();
        }
        if self.runtime_role.runs_workers() {
            work.start_global_workers();
        }
        work
    }
}

impl BackgroundWork {
    pub(crate) fn new(state: &AppState) -> Self {
        Self {
            state: state.clone(),
            stop: watch::channel(false).0,
            tasks: Vec::new(),
        }
    }

    pub(crate) fn start_auth_invalidations(&mut self) {
        let cache = self.state.auth_cache.clone();
        cache.reset(false);
        let auth = self.state.metadata.auth();
        let mut stopping = self.stopping();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = stopping.set() => {}
                Err(error) = auth.follow_auth_invalidations(|feed| cache.follow(feed)) => {
                    tracing::error!(%error, "auth invalidation listener could not start");
                }
            }
            cache.reset(false);
        });
        self.tasks.push(("auth invalidation listener", task));
    }

    fn start_global_workers(&mut self) {
        self.start_retention();
        self.start_invite_email_delivery();
        self.start_github_webhook_deliveries();
        self.start_github_pushes();
        self.start_github_pull_requests();
        self.start_github_run_imports();
        self.start_github_issue_imports();
        self.start_github_review_imports();
        self.start_github_review_bot_statuses();
        self.start_github_job_reads();
        self.start_github_job_log_reads();
        self.start_github_check_reconciliation();
        self.start_clerk_user_deletion();
        self.start_git_segment_recovery();
        if self.state.native_vcs_enabled {
            self.start_native_vcs_orphan_slab_sweep();
        }
        self.start_request_check_recovery();
        self.start_request_auto_merge();
        self.start_request_diff_stat_backfill();
        self.start_git_compaction(self.state.runtime_budgets.git_compaction_concurrency());
        self.start_dependency_analysis();
        self.start_source_blob_cleanup();
    }

    pub(crate) fn start_worker_wakeups(&mut self) {
        let jobs = self.state.metadata.jobs();
        let wakeups = Arc::clone(&self.state.wakeups);
        let mut stopping = self.stopping();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = stopping.set() => {}
                Err(error) = jobs.follow_worker_wakeups(
                    |name| wakeups.wake_named(name),
                    || wakeups.wake_all(),
                ) => {
                    tracing::error!(%error, "worker wakeup listener could not start");
                }
            }
        });
        self.tasks.push(("worker wakeup listener", task));
    }

    pub fn stop_signal(&self) -> watch::Sender<bool> {
        self.stop.clone()
    }

    pub(crate) fn stopping(&self) -> StopSignal {
        StopSignal(self.stop.subscribe())
    }

    pub async fn shutdown(self) {
        self.stop.send_replace(true);
        for (name, task) in self.tasks {
            if let Err(error) = task.await {
                tracing::error!(task = name, %error, "background loop exited unexpectedly");
            }
        }
    }

    pub(crate) fn spawn<F, Fut, T>(&mut self, spec: BackgroundLoop, pass: F)
    where
        F: Fn(AppState) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, ApiError>> + Send + 'static,
    {
        self.spawn_with_progress(spec, (), move |state, ()| {
            let attempt = pass(state);
            async move { ((), attempt.await.map(drop)) }
        });
    }

    pub(crate) fn spawn_with_progress<P, F, Fut>(
        &mut self,
        spec: BackgroundLoop,
        initial: P,
        pass: F,
    ) where
        P: Clone + Send + 'static,
        F: Fn(AppState, P) -> Fut + Send + 'static,
        Fut: Future<Output = (P, Result<(), ApiError>)> + Send + 'static,
    {
        let BackgroundLoop {
            name,
            cadence,
            readiness,
        } = spec;
        let state = self.state.clone();
        let mut stopped = self.stop.subscribe();
        let task = tokio::spawn(async move {
            let mut schedule = Schedule::new(cadence);
            let mut progress = initial;
            loop {
                tokio::select! {
                    _ = stopped.changed() => break,
                    _ = schedule.before_pass() => {},
                }
                let readiness_state = state.clone();
                let unchanged = progress.clone();
                let attempt = pass(state.clone(), progress.clone());
                let gated = matches!(readiness, Readiness::SchemaRequired);
                match tokio::spawn(async move {
                    if gated
                        && let Err(error) = readiness_state.metadata.admin().readiness_check().await
                    {
                        return (unchanged, Err(error.into()));
                    }
                    attempt.await
                })
                .await
                {
                    Ok((next, result)) => {
                        progress = next;
                        if let Err(error) = result {
                            tracing::warn!(
                                task = name,
                                error = %error.operator_diagnostic(),
                                "{name} failed; retrying"
                            );
                        }
                    }
                    Err(error) => tracing::error!(
                        task = name,
                        %error,
                        "{name} exited unexpectedly; retrying"
                    ),
                }
                tokio::select! {
                    _ = stopped.changed() => break,
                    _ = schedule.after_pass(&state) => {},
                }
            }
        });
        self.tasks.push((name, task));
    }
}

enum Schedule {
    AfterPass {
        delay: Duration,
        wakeup: Option<Wakeup>,
    },
    Fixed(Interval),
}

impl Schedule {
    fn new(cadence: Cadence) -> Self {
        match cadence {
            Cadence::AfterPass { delay, wakeup } => Self::AfterPass { delay, wakeup },
            Cadence::Fixed {
                period,
                missed_ticks,
            } => {
                let mut interval = tokio::time::interval(period);
                interval.set_missed_tick_behavior(missed_ticks);
                Self::Fixed(interval)
            }
        }
    }

    async fn before_pass(&mut self) {
        if let Self::Fixed(interval) = self {
            interval.tick().await;
        }
    }

    async fn after_pass(&self, state: &AppState) {
        let Self::AfterPass { delay, wakeup } = self else {
            return;
        };
        match wakeup {
            Some(wakeup) => tokio::select! {
                _ = state.wakeups.get(*wakeup).notified() => {},
                _ = tokio::time::sleep(*delay) => {},
            },
            None => tokio::time::sleep(*delay).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BackgroundWork;
    use crate::{
        after_commit::{AfterCommit, Wakeup},
        runtime_role::RuntimeRole,
        state::AppState,
    };
    use std::time::Duration;

    #[tokio::test]
    async fn api_wakeups_reach_a_separate_worker_through_postgres() {
        let mut api = AppState::test_state();
        api.runtime_role = RuntimeRole::Api;
        let mut worker = api.replica_for_tests();
        worker.runtime_role = RuntimeRole::Worker;
        let mut work = BackgroundWork::new(&worker);
        work.start_worker_wakeups();
        let auto_merge = worker.wakeups.get(Wakeup::AutoMerge);
        let woken = || tokio::time::timeout(Duration::from_secs(4), auto_merge.notified());

        woken().await.expect("subscribing wakes every worker loop");
        api.after_commit([AfterCommit::Wake(Wakeup::AutoMerge)]);
        woken().await.expect("an API wakeup reaches the worker");
        work.shutdown().await;
    }
}
