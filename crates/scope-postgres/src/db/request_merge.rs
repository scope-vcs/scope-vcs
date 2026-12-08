use super::{
    ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence, MergeRequestContentCommand,
    RepositoryMergeTurn, RequestStore, content_push_transactions::accept_and_persist_request_merge,
    entities, integer_columns::i64_to_u64,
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
            MergeGitHead, RequestLifecycleMutation, RequestViewMains, StoppedAutoMergeIntent,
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

mod outcomes;
use outcomes::{LandedMerge, RejectedMerge};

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
        let started = tokio::time::Instant::now();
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
        super::native_vcs::reject_native_backend(
            &tx,
            &repo_id,
            "native Scope VCS requests merge through the native merge path",
        )
        .await?;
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
        ..
    } = command;
    let claim = MergeClaim {
        request_id: &request_id,
        actor_user_id: &actor_user_id,
        expected_auto_merge: expected_auto_merge.as_ref(),
        expected_merge_evidence: &expected_merge_evidence,
        checked_at_unix: now_unix.saturating_add(elapsed_secs()),
    };
    let mut locked = LockedMerge::lock(tx, repo_id, &claim).await?;
    let git_head = entities::git_head::Entity::find_by_id(repo_id)
        .one(tx)
        .await?
        .map(|head| head.try_into_domain())
        .transpose()?;
    let view_mains = if locked.reads_view_main() {
        projections.refresh(tx, repo_id).await?;
        super::projection_read_models::request_view_mains(
            tx,
            repo_id,
            locked.context.record.content_version,
            &locked.context.views,
        )
        .await?
    } else {
        RequestViewMains::default()
    };
    let decided = locked
        .decide(
            tx,
            &claim,
            &view_mains,
            MergeLanding {
                git_head: MergeGitHead::observed(git_head.as_ref(), &expected_git_frontier),
                prepared_request_head_oid: &expected_request_head_oid,
                prepared_repository_change_version: expected_repo_change_version,
                merged_main_oid: &update.git_head.head_oid,
                merged_event_id,
                now_unix,
            },
        )
        .await;
    let outcome = match decided {
        Ok(outcome) => outcome,
        Err(refusal) => return Err(locked.refuse(tx, refusal).await),
    };
    let persisted = accept_and_persist_request_merge(
        tx,
        locked.repo_row.clone(),
        update,
        landing_file_mutation,
        origin,
        now_unix,
    )
    .await?;
    projections.landed();
    if !stack_children.is_empty() {
        projections.refresh(tx, repo_id).await?;
    }
    let git_head = persisted.git_head;
    let finished = locked
        .finish(
            tx,
            outcome,
            &actor_user_id,
            &git_head.head_oid,
            (&stack_children, now_unix),
        )
        .await?;
    finished
        .checks
        .ensure_fresh(now_unix.saturating_add(elapsed_secs()))?;
    Ok(LandedMerge {
        mutation: MergeRequestContentMutation {
            request: finished.request,
            git_head,
            queued_main_publication: persisted.queued_main_publication,
        },
        checks: finished.checks,
        stopped_auto_merges: finished.stopped_auto_merges,
    })
}

mod evidence;
mod landed;
mod native;
mod steps;
pub use native::{
    NativeRequestMergeCommand, NativeRequestMergeMutation, NativeRequestMergeRejection,
};
use steps::{LockedMerge, MergeClaim, MergeLanding};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use landed::complete_landed_requests;
pub use landed::{LandedRequestCandidate, LandedRequestCompletion, MainContains};
pub(super) use landed::{complete_main_push, land_request_merged_on_github, latest_main_advance};
