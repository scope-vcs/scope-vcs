use crate::{
    after_commit::AfterCommit, error::ApiError, repo_events::RepoChangeReason, state::AppState,
    vcs::MainMerge,
};
use futures_util::{StreamExt as _, stream};
use scope_domain::{
    repo_config::RepoConfig,
    repository::{RepoLifecycleState, access::RepositoryAccessContext},
    requests::{
        RequestChange, RequestMainCheck, RequestMergeSubject, RequestStackStatus, RequestState,
        request_policy,
    },
    views::ViewId,
};
use scope_postgres::db::{NativeZoneSeqs, RequestStateSnapshot};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{OnceCell, Semaphore};

const CACHED_CHECKS: usize = 1024;
const CONCURRENT_CHECKS: usize = 4;
const PAGE_WAIT: Duration = Duration::from_millis(250);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct MainCheckTarget {
    request_id: String,
    base_version: u64,
    head: String,
    view: ViewId,
}

#[derive(PartialEq, Eq)]
struct CheckKey {
    incarnation: String,
    policy: String,
    main: Option<String>,
    revision_id: String,
    target: MainCheckTarget,
}

#[derive(Default)]
struct CheckSlot {
    outcome: OnceCell<RequestMainCheck>,
    left_waiting: AtomicBool,
}

struct CheckBatch {
    config: RepoConfig,
    zones: NativeZoneSeqs,
    checks: Vec<(String, MainCheckTarget, Arc<CheckSlot>)>,
}

pub(crate) struct MainChecks {
    slots: Mutex<VecDeque<(CheckKey, Arc<CheckSlot>)>>,
    running: Semaphore,
    page_wait: Duration,
}

impl Default for MainChecks {
    fn default() -> Self {
        Self::waiting(if cfg!(test) {
            Duration::from_secs(30)
        } else {
            PAGE_WAIT
        })
    }
}

impl MainChecks {
    pub(crate) fn waiting(page_wait: Duration) -> Self {
        Self {
            slots: Mutex::default(),
            running: Semaphore::new(CONCURRENT_CHECKS),
            page_wait,
        }
    }

    #[expect(clippy::expect_used)]
    fn slot(&self, key: CheckKey) -> Arc<CheckSlot> {
        let mut slots = self
            .slots
            .lock()
            .expect("main check slot holders do not panic, so the lock is never poisoned");
        if let Some((_, slot)) = slots.iter().find(|(cached, _)| *cached == key) {
            return slot.clone();
        }
        let slot = Arc::<CheckSlot>::default();
        slots.push_front((key, slot.clone()));
        slots.truncate(CACHED_CHECKS);
        slot
    }
}

impl CheckSlot {
    fn outcome_or_leave_waiting(&self) -> RequestMainCheck {
        self.left_waiting.store(true, Ordering::SeqCst);
        self.outcome
            .get()
            .cloned()
            .unwrap_or(RequestMainCheck::Unfinished)
    }

    fn someone_left_before_it_finished(&self) -> bool {
        self.outcome.initialized() && self.left_waiting.swap(false, Ordering::SeqCst)
    }
}

impl MainCheckTarget {
    pub(crate) fn new(
        repo: &RepositoryAccessContext,
        id: &str,
        change: Option<&RequestChange>,
        subject: RequestMergeSubject<'_>,
    ) -> Option<Self> {
        let change = change?;
        let mergeable_onto_main = repo.record.lifecycle_state == RepoLifecycleState::Ready
            && subject.state == RequestState::Open
            && subject.has_pushed_head
            && change.base.parent_request_id().is_none()
            && change.stack_status == RequestStackStatus::Main;
        mergeable_onto_main.then(|| Self {
            request_id: id.to_owned(),
            base_version: change.base_version,
            head: change.head_oid.clone(),
            view: subject.view.clone(),
        })
    }

    fn of_snapshot(snapshot: &RequestStateSnapshot) -> Option<Self> {
        let request = &snapshot.request;
        if !request_policy(request, super::viewer(snapshot), &snapshot.repository.views)
            .change_visible
        {
            return None;
        }
        Self::new(
            &snapshot.repository,
            &request.id,
            request.change.as_ref(),
            RequestMergeSubject::new(request, &snapshot.view_mains),
        )
    }

    fn unfinished(targets: Vec<Self>) -> HashMap<String, RequestMainCheck> {
        targets
            .into_iter()
            .map(|target| (target.request_id, RequestMainCheck::Unfinished))
            .collect()
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn check_all(
        state: &AppState,
        repo: &RepositoryAccessContext,
        main: Option<&str>,
        targets: Vec<Self>,
    ) -> HashMap<String, RequestMainCheck> {
        if targets.is_empty() {
            return HashMap::new();
        }
        let heads = targets
            .iter()
            .map(|target| {
                (
                    target.request_id.clone(),
                    target.head.clone(),
                    target.base_version,
                )
            })
            .collect();
        let revisions = match state
            .metadata
            .requests()
            .main_based_revisions(&repo.record.id, heads)
            .await
        {
            Ok(revisions) => revisions,
            Err(error) => {
                tracing::warn!(error = %ApiError::from(error).operator_diagnostic(), "could not read revisions to check against main");
                return Self::unfinished(targets);
            }
        };
        let (known, missing) = targets
            .into_iter()
            .partition::<Vec<_>, _>(|target| revisions.contains_key(&target.request_id));
        let revised = known
            .into_iter()
            .map(|target| (revisions[&target.request_id].clone(), target))
            .collect();
        let mut outcomes = Self::unfinished(missing);
        outcomes.extend(Self::check_revisions(state, repo, main, revised).await);
        outcomes
    }

    async fn check_revisions(
        state: &AppState,
        repo: &RepositoryAccessContext,
        main: Option<&str>,
        targets: Vec<(String, Self)>,
    ) -> HashMap<String, RequestMainCheck> {
        if targets.is_empty() {
            return HashMap::new();
        }
        let (config, zones) = match state
            .metadata
            .repositories()
            .main_to_check_against(repo, main)
            .await
        {
            Ok(inputs) => inputs,
            Err(error) => {
                tracing::warn!(error = %ApiError::from(error).operator_diagnostic(), "could not read main to check requests against it");
                return Self::unfinished(targets.into_iter().map(|(_, target)| target).collect());
            }
        };
        let policy = scope_vcs::policy_digest(&config);
        let checks = targets
            .into_iter()
            .map(|(revision_id, target)| {
                let slot = state.main_checks.slot(CheckKey {
                    incarnation: repo.record.incarnation_id.clone(),
                    policy: policy.clone(),
                    main: main.map(str::to_owned),
                    revision_id: revision_id.clone(),
                    target: target.clone(),
                });
                (revision_id, target, slot)
            })
            .collect::<Vec<_>>();
        let (finished, unfinished) = checks
            .into_iter()
            .partition::<Vec<_>, _>(|(.., slot)| slot.outcome.initialized());
        let mut outcomes = finished
            .into_iter()
            .filter_map(|(_, target, slot)| Some((target.request_id, slot.outcome.get()?.clone())))
            .collect::<HashMap<_, _>>();
        if unfinished.is_empty() {
            return outcomes;
        }
        let waiting = unfinished
            .iter()
            .map(|(_, target, slot)| (target.request_id.clone(), slot.clone()))
            .collect::<Vec<_>>();
        let batch = CheckBatch {
            config,
            zones,
            checks: unfinished,
        };
        let running = tokio::spawn(batch.run(state.clone(), repo.clone()));
        match tokio::time::timeout(state.main_checks.page_wait, running).await {
            Ok(Ok(checked)) => outcomes.extend(checked),
            Ok(Err(_)) | Err(_) => outcomes.extend(
                waiting
                    .into_iter()
                    .map(|(id, slot)| (id, slot.outcome_or_leave_waiting())),
            ),
        }
        outcomes
    }
}

impl CheckBatch {
    async fn run(
        self,
        state: AppState,
        repo: RepositoryAccessContext,
    ) -> HashMap<String, RequestMainCheck> {
        let Self {
            config,
            zones,
            checks,
        } = self;
        let slots = checks
            .iter()
            .map(|(.., slot)| slot.clone())
            .collect::<Vec<_>>();
        let outcomes = stream::iter(checks)
            .map(|(revision_id, target, slot)| {
                let (state, repo, config, zones) = (&state, &repo, &config, &zones);
                async move {
                    let outcome = slot
                        .outcome
                        .get_or_try_init(|| {
                            target.check(state, repo, (config, zones), &revision_id)
                        })
                        .await;
                    let outcome = match outcome {
                        Ok(outcome) => outcome.clone(),
                        Err(not_kept) => not_kept,
                    };
                    (target.request_id.clone(), outcome)
                }
            })
            .buffer_unordered(CONCURRENT_CHECKS)
            .collect()
            .await;
        let mut changed = false;
        for slot in slots {
            changed |= slot.someone_left_before_it_finished();
        }
        if changed {
            state.after_commit([AfterCommit::request_summary(
                &repo.incarnation(),
                RepoChangeReason::RequestStackUpdated,
            )]);
        }
        outcomes
    }
}

impl MainCheckTarget {
    async fn check(
        &self,
        state: &AppState,
        repo: &RepositoryAccessContext,
        (config, zones): (&RepoConfig, &NativeZoneSeqs),
        revision_id: &str,
    ) -> Result<RequestMainCheck, RequestMainCheck> {
        let _running = state
            .main_checks
            .running
            .acquire()
            .await
            .map_err(|_| RequestMainCheck::Unfinished)?;
        let merged = crate::vcs::merge_onto_main(
            state,
            &repo.record,
            config,
            &self.view,
            zones,
            (&self.request_id, revision_id, &self.head),
        )
        .await;
        match merged {
            Ok(MainMerge::Merges) => Ok(RequestMainCheck::Clean),
            Ok(MainMerge::Conflicts(paths)) => Ok(RequestMainCheck::of_conflicts(paths)),
            Ok(MainMerge::Outdated) => Err(RequestMainCheck::Outdated),
            Err(error) => {
                tracing::warn!(request_id = self.request_id, error = %error.operator_diagnostic(), "could not check request against main");
                Err(RequestMainCheck::Unfinished)
            }
        }
    }
}

pub(super) async fn check(
    state: &AppState,
    snapshot: &mut RequestStateSnapshot,
) -> Result<(), ApiError> {
    let Some(target) = MainCheckTarget::of_snapshot(snapshot) else {
        return Ok(());
    };
    let revision = snapshot
        .revision
        .as_ref()
        .filter(|revision| revision.new_head_oid == target.head);
    snapshot.main_check = match revision {
        Some(revision) => MainCheckTarget::check_revisions(
            state,
            &snapshot.repository,
            snapshot.current_main_oid.as_deref(),
            vec![(revision.id.clone(), target)],
        )
        .await
        .remove(&snapshot.request.id)
        .unwrap_or(RequestMainCheck::Unfinished),
        None => RequestMainCheck::Unfinished,
    };
    snapshot
        .request
        .change_mut()?
        .apply_main_check(&snapshot.main_check);
    Ok(())
}
