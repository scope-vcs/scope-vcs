use crate::{
    after_commit::Wakeup,
    config::RuntimeRole,
    dependency_analysis,
    error::ApiError,
    persistence::unix_now,
    retention,
    state::AppState,
    use_cases::{
        account_deletion, github, invite_email_delivery, request_auto_merge, request_checks,
    },
    vcs::{compaction, replacement, rotation},
};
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

enum Cadence {
    AfterPass {
        delay: Duration,
        wakeup: Option<Wakeup>,
    },
    Fixed {
        period: Duration,
        missed_ticks: MissedTickBehavior,
    },
}

struct BackgroundLoop {
    name: &'static str,
    cadence: Cadence,
    schema_required: bool,
}

fn after_pass(name: &'static str, delay_secs: u64, wakeup: Option<Wakeup>) -> BackgroundLoop {
    BackgroundLoop {
        name,
        cadence: Cadence::AfterPass {
            delay: Duration::from_secs(delay_secs),
            wakeup,
        },
        schema_required: true,
    }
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
            work.start_clerk_key_refresh();
        }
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

    pub(crate) fn start_clerk_key_refresh(&mut self) {
        let stopping = self.stopping();
        self.fixed(
            "Clerk signing key refresh",
            60,
            MissedTickBehavior::Skip,
            false,
            move |state| {
                let mut stopping = stopping.clone();
                async move {
                    tokio::select! {
                        () = stopping.set() => Ok(()),
                        result = state.clerk.refresh_signing_keys() => result,
                    }
                }
            },
        );
    }

    fn start_global_workers(&mut self) {
        use github::{
            check_results::reconcile_github_checks_once, issue_imports::import_due_github_issues,
            job_logs::read_due_github_job_logs, main_sync,
            pull_requests::run_due_github_pull_requests, pushes,
            review_bot_statuses::reconcile_due_review_bot_statuses,
            review_imports::import_due_github_reviews, run_imports::import_due_github_runs,
            webhook_deliveries::process_and_gather_github_deliveries,
            workflow_jobs::retry_github_workflow_job_reads_once,
            workflow_runs::retry_github_workflow_run_reads_once,
        };
        use tokio::time::MissedTickBehavior::{Burst, Delay, Skip};
        macro_rules! due {
            ($($name:literal, $secs:literal, $wakeup:ident => $pass:path;)*) => {$(
                let pass = |state: AppState| async move { $pass(&state, unix_now()?).await };
                self.after($name, $secs, Some(Wakeup::$wakeup), pass);
            )*};
        }
        self.fixed("retention", 3600, Burst, false, |state| async move {
            retention::apply_retention(&state).await
        });
        self.after(
            "invite email delivery pass",
            15,
            Some(Wakeup::InviteEmails),
            |state| async move {
                invite_email_delivery::deliver_due_invite_emails(&state, &unix_now).await
            },
        );
        self.after(
            "GitHub webhook delivery pass",
            30,
            Some(Wakeup::GitHubWebhookDeliveries),
            |state| async move { process_and_gather_github_deliveries(&state).await },
        );
        due! {
            "GitHub pull request pass", 5, GitHubPullRequests => run_due_github_pull_requests;
            "GitHub run import pass", 10, GitHubRunImports => import_due_github_runs;
            "GitHub issue import pass", 10, GitHubIssueImports => import_due_github_issues;
            "GitHub review import pass", 30, GitHubReviewImports => import_due_github_reviews;
            "GitHub review bot status pass", 30, GitHubReviewBotStatuses =>
                reconcile_due_review_bot_statuses;
            "GitHub job read pass", 30, GitHubJobReads => retry_github_workflow_job_reads_once;
        }
        for _ in 0..main_sync::WORKERS {
            let wakeup = Some(Wakeup::GitHubMainSyncs);
            self.after("GitHub main sync pass", 15, wakeup, |state| async move {
                main_sync::sync_due_github_main(&state, unix_now()?).await
            });
        }
        let queue = Arc::new(pushes::Queue::default());
        for worker in 0..pushes::WORKERS {
            let (stop, queue) = (self.stopping(), queue.clone());
            let wakeup = Some(Wakeup::GitHubPushes);
            self.after("GitHub push pass", 5, wakeup, move |state| {
                let (stop, queue) = (stop.clone(), queue.clone());
                async move {
                    pushes::push_due_github_branches(&state, &queue, worker, &stop, unix_now).await
                }
            });
        }
        self.after(
            "GitHub job log read pass",
            30,
            Some(Wakeup::GitHubJobLogs),
            |state| async move { read_due_github_job_logs(&state).await },
        );
        self.fixed(
            "GitHub check reconciliation",
            30,
            Skip,
            true,
            |state| async move {
                let now = unix_now()?;
                let checks = reconcile_github_checks_once(&state, now).await;
                checks.and(retry_github_workflow_run_reads_once(&state, now).await)
            },
        );
        let clerk = Some(Wakeup::ClerkUserDeletion);
        self.after("Clerk user deletion pass", 30, clerk, |state| async move {
            account_deletion::delete_due_clerk_users(&state, &unix_now).await
        });
        self.fixed(
            "native VCS history archive",
            3600,
            Delay,
            false,
            |state| async move {
                let processed = compaction::sweep_history(&state, state.native_vcs_history).await?;
                tracing::debug!(processed, "native VCS history archive completed");
                Ok(())
            },
        );
        self.fixed(
            "native VCS orphan slab sweep",
            600,
            Burst,
            false,
            |state| async move { compaction::sweep_orphan_slabs(&state).await },
        );
        if self.state.native_rollout.replace_slabs {
            self.after("native VCS slab replacement", 2, None, |state| async move {
                replacement::replace_one(&state).await
            });
        }
        if self.state.native_rollout.delete_retired {
            self.after(
                "native VCS retired slab deletion",
                600,
                None,
                |state| async move { compaction::reclaim_retired_slabs(&state).await },
            );
        }
        if self.state.rotate_inline {
            let stopping = self.stopping();
            self.spawn_with_progress(
                after_pass("native VCS inline key rotation", 1, None),
                Default::default(),
                move |state, after| rotation::rotate_inline_pass(state, after, stopping.clone()),
            );
        }
        self.spawn_with_progress(
            after_pass("request check recovery", 30, None),
            request_checks::RequestCheckRecoveryCursor::default(),
            |state, mut cursor| async move {
                let result = request_checks::reconcile_request_checks_once(&state, &mut cursor);
                let result = result.await.map(drop);
                (cursor, result)
            },
        );
        due! {
            "request auto-merge reconciliation", 5, AutoMerge => request_auto_merge::reconcile_once;
        }
        let stop = self.stopping();
        self.after(
            "request dependency diff pass",
            30,
            Some(Wakeup::RequestDependencyDiffs),
            move |state| {
                let stop = stop.clone();
                let limit = dependency_analysis::ANALYSIS_TIMEOUT;
                async move { dependency_analysis::diff_new_revisions(&state, limit, stop).await }
            },
        );
        let queue = Arc::new(dependency_analysis::Queue::default());
        for worker in 0..dependency_analysis::WORKERS {
            let (stop, queue) = (self.stopping(), queue.clone());
            self.after("dependency analysis", 1, None, move |state| {
                let (stop, queue) = (stop.clone(), queue.clone());
                async move {
                    dependency_analysis::analyze_until_idle(&state, &queue, worker, &stop).await
                }
            });
        }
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

    fn after<F, Fut, T>(&mut self, name: &'static str, secs: u64, wakeup: Option<Wakeup>, pass: F)
    where
        F: Fn(AppState) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, ApiError>> + Send + 'static,
    {
        self.spawn(after_pass(name, secs, wakeup), pass);
    }

    fn fixed<F, Fut, T>(
        &mut self,
        name: &'static str,
        period_secs: u64,
        missed_ticks: MissedTickBehavior,
        schema_required: bool,
        pass: F,
    ) where
        F: Fn(AppState) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, ApiError>> + Send + 'static,
    {
        let period = Duration::from_secs(period_secs);
        let cadence = Cadence::Fixed {
            period,
            missed_ticks,
        };
        let spec = BackgroundLoop {
            name,
            cadence,
            schema_required,
        };
        self.spawn(spec, pass);
    }

    fn spawn<F, Fut, T>(&mut self, spec: BackgroundLoop, pass: F)
    where
        F: Fn(AppState) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, ApiError>> + Send + 'static,
    {
        self.spawn_with_progress(spec, (), move |state, ()| {
            let attempt = pass(state);
            async move { ((), attempt.await.map(drop)) }
        });
    }

    fn spawn_with_progress<P, F, Fut>(&mut self, spec: BackgroundLoop, initial: P, pass: F)
    where
        P: Clone + Send + 'static,
        F: Fn(AppState, P) -> Fut + Send + 'static,
        Fut: Future<Output = (P, Result<(), ApiError>)> + Send + 'static,
    {
        let BackgroundLoop {
            name,
            cadence,
            schema_required,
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
                match tokio::spawn(async move {
                    if schema_required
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
        config::RuntimeRole,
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
