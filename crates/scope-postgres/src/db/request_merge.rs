use super::{
    MergeRequestContentCommand, RepositoryMergeTurn, RequestStore,
    content_push_transactions::accept_and_persist_request_merge,
    entities,
    integer_columns::i64_to_u64,
    repository_access::repository_access,
    request_auto_merge::{
        StoredIntent, lock_active_intent_for_request, persist_existing_auto_merge_mutation,
    },
    request_lifecycle_effects::persist_lifecycle_mutation,
    request_revision_rows::latest_revision_for_request,
    request_rows::request_by_id,
};
use crate::db::{
    git_compaction::commit_scheduling_git_compaction,
    locks::{RepositoryLock, lock_repository},
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, EntityTrait, QuerySelect, TransactionTrait};
use {
    crate::error::PostgresError,
    scope_domain::{
        repository::git::GitHead,
        requests::{
            ExpectedAutoMergeClaim, MainAdvanceKind, MergeAutoMerge, MergeCommitFacts,
            MergeDecision, MergeFacts, MergeGitHead, MergeReadinessFacts, MergeRefusal, MergeStep,
            RequestActor, RequestLifecycleMutation, RequestViewMains, StoppedAutoMergeIntent,
            StoredAutoMergeClaim, decide_merge, request_checks_outcome,
        },
    },
};

#[derive(Clone, Debug)]
pub struct MergeRequestContentMutation {
    pub request: RequestLifecycleMutation,
    pub git_head: GitHead,
    pub queued_main_publication: bool,
}

#[derive(Debug)]
pub struct MergeRequestContentsOutcome {
    pub landed: Vec<MergeRequestContentMutation>,
    pub rejected: Option<PostgresError>,
    pub stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
}

struct RejectedMerge {
    error: PostgresError,
    auto_merge_stop: Option<StoppedAutoMergeIntent>,
}

struct LandedMerge {
    mutation: MergeRequestContentMutation,
    checks: evidence::LockedMergeChecks,
    stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
}

impl<E> From<E> for RejectedMerge
where
    PostgresError: From<E>,
{
    fn from(error: E) -> Self {
        Self {
            error: error.into(),
            auto_merge_stop: None,
        }
    }
}

impl RejectedMerge {
    fn after_auto_merge_stop(error: PostgresError, stop: StoppedAutoMergeIntent) -> Self {
        Self {
            error,
            auto_merge_stop: Some(stop),
        }
    }
}

impl RequestStore {
    pub async fn merge_request_content(
        &self,
        turn: &RepositoryMergeTurn,
        command: MergeRequestContentCommand,
    ) -> Result<MergeRequestContentMutation, PostgresError> {
        let mut outcome = self.merge_request_contents(turn, vec![command]).await?;
        match outcome.rejected {
            Some(error) => Err(error),
            None => outcome
                .landed
                .pop()
                .ok_or_else(|| PostgresError::internal_message("merge landed nothing")),
        }
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_request_contents", merges = commands.len()))]
    pub async fn merge_request_contents(
        &self,
        turn: &RepositoryMergeTurn,
        commands: Vec<MergeRequestContentCommand>,
    ) -> Result<MergeRequestContentsOutcome, PostgresError> {
        let started = std::time::Instant::now();
        self.merge_request_contents_with_clock(
            turn,
            commands,
            || started.elapsed().as_secs(),
            || {},
        )
        .await
    }

    async fn merge_request_contents_with_clock(
        &self,
        turn: &super::RepositoryMergeTurn,
        commands: Vec<MergeRequestContentCommand>,
        elapsed_secs: impl Fn() -> u64,
        on_projection_fold: impl Fn(),
    ) -> Result<MergeRequestContentsOutcome, PostgresError> {
        let Some(first) = commands.first() else {
            return Ok(MergeRequestContentsOutcome {
                landed: Vec::new(),
                rejected: None,
                stopped_auto_merges: Vec::new(),
            });
        };
        let repo_id = scope_domain::repository::repo_id(&first.owner, &first.name);
        if commands.iter().any(|command| {
            scope_domain::repository::repo_id(&command.owner, &command.name) != repo_id
        }) {
            return Err(PostgresError::internal_message(
                "merged requests belong to different repositories",
            ));
        }
        let commit_unix = first.now_unix;
        let tx = self.db.begin().await?;
        lock_repository(&tx, &repo_id, RepositoryLock::MainWrite).await?;
        turn.fence(&tx, &repo_id).await?;
        let merging = commands
            .iter()
            .map(|command| command.request_id.as_str())
            .collect::<Vec<_>>();
        super::request_stack::lock_graphs(&tx, &repo_id, &merging).await?;
        let mut landed = Vec::with_capacity(commands.len());
        let mut rejected = None;
        let mut rejected_auto_merge_stop = None;
        let mut keeps_writes = false;
        let mut projections = BatchProjections::default();
        for (index, command) in commands.into_iter().enumerate() {
            tx.execute_unprepared(&format!("SAVEPOINT merge_{index}"))
                .await?;
            projections.save();
            match merge_one_request(&tx, &repo_id, command, &elapsed_secs, &mut projections).await {
                Ok(merge) => {
                    landed.push(merge);
                    keeps_writes = true;
                }
                Err(rejection) => {
                    if rejection.auto_merge_stop.is_some() {
                        keeps_writes = true;
                        rejected_auto_merge_stop = rejection.auto_merge_stop;
                    } else {
                        tx.execute_unprepared(&format!("ROLLBACK TO SAVEPOINT merge_{index}"))
                            .await?;
                        projections.restore(index);
                    }
                    rejected = Some(rejection.error);
                    break;
                }
            }
        }
        loop {
            let committed_at = commit_unix.saturating_add(elapsed_secs());
            if let Some((expired, error)) = landed.iter().enumerate().find_map(|(index, merge)| {
                merge
                    .checks
                    .ensure_fresh(committed_at)
                    .err()
                    .map(|error| (index, error))
            }) {
                tx.execute_unprepared(&format!("ROLLBACK TO SAVEPOINT merge_{expired}"))
                    .await?;
                projections.restore(expired);
                landed.truncate(expired);
                rejected = Some(error);
                rejected_auto_merge_stop = None;
                keeps_writes = expired > 0;
            }
            if !keeps_writes {
                tx.rollback().await?;
                break;
            }
            if !projections.refresh(&tx, &repo_id).await? {
                if landed.is_empty() {
                    tx.commit().await?;
                } else {
                    commit_scheduling_git_compaction(tx, &repo_id, commit_unix).await?;
                }
                break;
            }
            on_projection_fold();
        }
        let stopped_auto_merges = landed
            .iter()
            .flat_map(|merge| merge.stopped_auto_merges.iter().cloned())
            .chain(rejected_auto_merge_stop)
            .collect();
        Ok(MergeRequestContentsOutcome {
            landed: landed.into_iter().map(|merge| merge.mutation).collect(),
            rejected,
            stopped_auto_merges,
        })
    }
}

#[derive(Default)]
struct BatchProjections {
    stale: bool,
    stale_at_savepoints: Vec<bool>,
}

impl BatchProjections {
    fn save(&mut self) {
        self.stale_at_savepoints.push(self.stale);
    }

    fn restore(&mut self, savepoint: usize) {
        self.stale = self.stale_at_savepoints[savepoint];
    }

    fn landed(&mut self) {
        self.stale = true;
    }

    async fn refresh(
        &mut self,
        tx: &DatabaseTransaction,
        repo_id: &str,
    ) -> Result<bool, PostgresError> {
        if !std::mem::take(&mut self.stale) {
            return Ok(false);
        }
        let content_version = entities::repository::Entity::find_by_id(repo_id)
            .select_only()
            .column(entities::repository::Column::ContentVersion)
            .into_tuple::<i64>()
            .one(tx)
            .await?
            .ok_or_else(|| PostgresError::not_found("repository not found"))?;
        super::projection_read_models::fold_live_projection_read_models(
            tx,
            repo_id,
            i64_to_u64(content_version, "repository content version")?,
        )
        .await?;
        Ok(true)
    }
}

async fn merge_one_request(
    tx: &DatabaseTransaction,
    repo_id: &str,
    command: MergeRequestContentCommand,
    elapsed_secs: &impl Fn() -> u64,
    projections: &mut BatchProjections,
) -> Result<LandedMerge, RejectedMerge> {
    let MergeRequestContentCommand {
        stack_children,
        owner,
        name,
        request_id,
        actor_user_id,
        merged_event_id,
        expected_git_frontier,
        expected_repo_change_version,
        expected_request_head_oid,
        expected_auto_merge,
        expected_merge_evidence,
        update,
        landing_file_mutation,
        origin,
        now_unix,
    } = command;

    let observed = request_by_id(tx, &request_id)
        .await?
        .filter(|request| request.repo_id == repo_id)
        .ok_or_else(|| PostgresError::not_found("request not found"))?;
    let request = super::request_stack::lock_graph(tx, &observed, None).await?;
    if request.repo_id != repo_id {
        return Err(PostgresError::not_found("request not found").into());
    }
    let locked_auto_merge = match &expected_auto_merge {
        Some(expected) => {
            entities::request_auto_merge_intent::Entity::find_by_id(&expected.intent_id)
                .lock_exclusive()
                .one(tx)
                .await?
                .map(StoredIntent::from_model)
                .transpose()?
        }
        None => lock_active_intent_for_request(tx, &request.id).await?,
    };
    let latest_revision = latest_revision_for_request(tx, &request.id).await?;
    let actor_exists = entities::user::Entity::find_by_id(&actor_user_id)
        .one(tx)
        .await?
        .is_some();
    let repo_row = entities::repository::Entity::find_by_id(repo_id)
        .one(tx)
        .await?
        .ok_or_else(|| PostgresError::not_found(format!("repo {owner}/{name} not found")))?;
    let context = repository_access(tx, repo_id, Some(&actor_user_id))
        .await?
        .ok_or_else(|| PostgresError::not_found(format!("repo {owner}/{name} not found")))?;
    let git_frontier = entities::git_head::Entity::find_by_id(repo_id)
        .one(tx)
        .await?
        .map(|head| head.try_into_domain())
        .transpose()?
        .map(|head| head.frontier());
    let checks = evidence::locked_merge_checks(
        tx,
        &request,
        &expected_merge_evidence,
        now_unix.saturating_add(elapsed_secs()),
    )
    .await;
    let view_mains = if checks.is_ok() && request.reads_view_main(&context.views) {
        projections.refresh(tx, repo_id).await?;
        super::projection_read_models::request_view_mains(
            tx,
            &request.repo_id,
            context.record.content_version,
            &context.views,
        )
        .await?
    } else {
        RequestViewMains::default()
    };
    let readiness = match &checks {
        Ok(checks) => Some((
            view_mains,
            request_checks_outcome(
                &request.id,
                &request.change()?.head_oid,
                checks.evaluation.as_ref(),
                &checks.results,
            ),
            super::github::review_bot_statuses::reviews_outcome(tx, &request, &context.views)
                .await?,
        )),
        Err(_) => None,
    };
    let decision = decide_merge(
        MergeFacts {
            request: &request,
            repository_id: repo_id,
            repository_lifecycle: context.record.lifecycle_state,
            actor: RequestActor {
                access: &context.access,
                is_invitee: false,
                views: &context.views,
            },
            actor_user_id: &actor_user_id,
        },
        MergeStep::Commit(Box::new(MergeCommitFacts {
            latest_revision: latest_revision.as_ref(),
            auto_merge: match (&expected_auto_merge, &locked_auto_merge) {
                (Some(expected), stored) => MergeAutoMerge::Claimed {
                    expected: ExpectedAutoMergeClaim {
                        revision_id: &expected.revision_id,
                        head_oid: &expected.head_oid,
                        claim_token: &expected.claim_token,
                        fulfilled_event_id: &expected.fulfilled_event_id,
                    },
                    stored: stored.as_ref().map(|stored| StoredAutoMergeClaim {
                        intent: &stored.intent,
                        claim_token: stored.model.claim_token.as_deref(),
                        claim_expires_at_unix: stored
                            .model
                            .claim_expires_at_unix
                            .and_then(|expires| u64::try_from(expires).ok()),
                    }),
                },
                (None, Some(stored)) => MergeAutoMerge::Active(&stored.intent),
                (None, None) => MergeAutoMerge::None,
            },
            actor_exists,
            repository_incarnation_id: &repo_row.incarnation_id,
            repository_change_version: context.record.change_version,
            git_head: MergeGitHead::observed(git_frontier.as_ref(), &expected_git_frontier),
            readiness: readiness.as_ref().map(|(view_mains, checks, reviews)| {
                MergeReadinessFacts {
                    view_mains,
                    checks: *checks,
                    reviews: *reviews,
                }
            }),
            prepared_request_head_oid: &expected_request_head_oid,
            prepared_repository_change_version: expected_repo_change_version,
            merged_main_oid: &update.git_head.head_oid,
            merged_event_id,
            now_unix,
        })),
    );
    let outcome = match decision {
        Ok(MergeDecision::Merge(outcome)) => *outcome,
        Ok(MergeDecision::Proceed) => {
            return Err(PostgresError::internal_message("merge commit was not decided").into());
        }
        Err(MergeRefusal::Rejected(error)) => return Err(PostgresError::from(error).into()),
        Err(MergeRefusal::RepositoryMoved) => {
            return Err(PostgresError::repository_moved(
                "repo changed since merge was prepared; retry merge",
            )
            .into());
        }
        Err(MergeRefusal::ReadinessUnavailable) => {
            return Err(checks
                .err()
                .unwrap_or_else(|| {
                    PostgresError::internal_message("merge readiness was not loaded")
                })
                .into());
        }
        Err(MergeRefusal::AutoMergeStopped { error, stop }) => {
            let locked = locked_auto_merge.ok_or_else(|| {
                PostgresError::internal_message("stopped an auto-merge that was not locked")
            })?;
            persist_existing_auto_merge_mutation(tx, locked.model, &stop).await?;
            let stopped = stop.stopped().ok_or_else(|| {
                PostgresError::internal_message("a stopped auto-merge has no reason")
            })?;
            return Err(RejectedMerge::after_auto_merge_stop(error.into(), stopped));
        }
    };
    let checks = checks?;

    let persisted = accept_and_persist_request_merge(
        tx,
        repo_row,
        update,
        landing_file_mutation,
        origin,
        now_unix,
    )
    .await?;
    projections.landed();
    let git_head = persisted.git_head;

    persist_lifecycle_mutation(tx, &outcome.request.request, &outcome.request.events).await?;
    super::request_links::close_requests_resolved_by_merge(
        tx,
        &outcome.request.request,
        &context.views,
        now_unix,
    )
    .await?;
    record_main_advance(
        tx,
        repo_id,
        &actor_user_id,
        MainAdvanceKind::NativeMerge,
        now_unix,
    )
    .await?;
    let fulfilled = outcome.fulfill_auto_merge(&git_head.head_oid, now_unix)?;
    let request_mutation = match (fulfilled, locked_auto_merge) {
        (Some(fulfilled), Some(locked)) => {
            persist_existing_auto_merge_mutation(tx, locked.model, &fulfilled).await?;
            RequestLifecycleMutation {
                request: fulfilled.request,
                events: outcome
                    .request
                    .events
                    .into_iter()
                    .chain(std::iter::once(fulfilled.event))
                    .collect(),
            }
        }
        _ => outcome.request,
    };
    let mut stopped_auto_merges = Vec::new();
    if !stack_children.is_empty() {
        projections.refresh(tx, repo_id).await?;
    }
    super::request_stack::retarget_children(
        tx,
        &request_mutation.request,
        &stack_children,
        &context.views,
        now_unix,
        &mut stopped_auto_merges,
    )
    .await?;
    checks.ensure_fresh(now_unix.saturating_add(elapsed_secs()))?;
    Ok(LandedMerge {
        mutation: MergeRequestContentMutation {
            request: request_mutation,
            git_head,
            queued_main_publication: persisted.queued_main_publication,
        },
        checks,
        stopped_auto_merges,
    })
}

mod evidence;
mod landed;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use landed::complete_landed_requests;
use landed::record_main_advance;
pub use landed::{LandedRequestCandidate, LandedRequestCompletion, MainContains};
pub(super) use landed::{complete_main_push, land_request_merged_on_github, latest_main_advance};
