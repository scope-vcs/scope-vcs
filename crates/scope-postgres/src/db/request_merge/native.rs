use super::{
    ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence, LockedMerge, MergeClaim, MergeLanding,
    RejectedMerge,
};
use crate::{
    db::{
        NativeCommit, RequestStackChildFacts, RequestStore,
        locks::{RepositoryLock, lock_repository},
        native_vcs,
        request_stack::{children, lock_graphs},
    },
    error::PostgresError,
};
use scope_domain::{
    requests::{MergeGitHead, RequestLifecycleMutation, StoppedAutoMergeIntent},
    views::ZoneId,
};
use scope_vcs::CommittedZone;
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct NativeRequestMergeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub merged_event_id: String,
    pub expected_request_head_oid: String,
    pub expected_auto_merge: Option<ExpectedRequestAutoMerge>,
    pub expected_merge_evidence: ExpectedRequestMergeEvidence,
    pub commit: NativeCommit,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct NativeRequestMergeMutation {
    pub request: RequestLifecycleMutation,
    pub committed_zones: BTreeMap<ZoneId, CommittedZone>,
    pub main_oid: String,
    pub stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
}

#[derive(Debug)]
pub struct NativeRequestMergeRejection {
    pub error: PostgresError,
    pub stopped_auto_merge: Option<StoppedAutoMergeIntent>,
}

impl From<PostgresError> for NativeRequestMergeRejection {
    fn from(error: PostgresError) -> Self {
        Self {
            error,
            stopped_auto_merge: None,
        }
    }
}

impl From<RejectedMerge> for NativeRequestMergeRejection {
    fn from(rejected: RejectedMerge) -> Self {
        Self {
            error: rejected.error,
            stopped_auto_merge: rejected.auto_merge_stop,
        }
    }
}

const SAVEPOINT: &str = "native_request_merge";

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_native_request"))]
    pub async fn merge_native_request(
        &self,
        command: NativeRequestMergeCommand,
    ) -> Result<NativeRequestMergeMutation, NativeRequestMergeRejection> {
        let repo_id = command.commit.repo_id.clone();
        let tx = self.db.begin().await.map_err(PostgresError::from)?;
        lock_repository(&tx, &repo_id, RepositoryLock::MainWrite).await?;
        lock_graphs(&tx, &repo_id, &[command.request_id.as_str()]).await?;
        match merge_in(&tx, &repo_id, &command).await {
            Ok(merged) => {
                tx.commit().await.map_err(PostgresError::from)?;
                Ok(merged)
            }
            Err(rejected) if rejected.auto_merge_stop.is_some() => {
                tx.commit().await.map_err(PostgresError::from)?;
                Err(rejected.into())
            }
            Err(rejected) => Err(rejected.into()),
        }
    }
}

async fn merge_in(
    tx: &DatabaseTransaction,
    repo_id: &str,
    command: &NativeRequestMergeCommand,
) -> Result<NativeRequestMergeMutation, RejectedMerge> {
    let claim = MergeClaim {
        request_id: &command.request_id,
        actor_user_id: &command.actor_user_id,
        expected_auto_merge: command.expected_auto_merge.as_ref(),
        expected_merge_evidence: &command.expected_merge_evidence,
        checked_at_unix: command.now_unix,
    };
    let mut locked = LockedMerge::lock(tx, repo_id, &claim).await?;
    let onto = native_vcs::main_oid(tx, repo_id, None).await?;
    let view_mains = if locked.reads_view_main() {
        native_vcs::view_mains(tx, repo_id, &locked.context.views).await?
    } else {
        Default::default()
    };
    tx.execute_unprepared(&format!("SAVEPOINT {SAVEPOINT}"))
        .await
        .map_err(PostgresError::from)?;
    let committed_zones = native_vcs::commit_in(tx, &command.commit).await?;
    let main_oid = native_vcs::main_oid(tx, repo_id, None)
        .await?
        .ok_or_else(|| PostgresError::conflict("native main is empty after the merge"))?;
    let decided = locked
        .decide(
            tx,
            &claim,
            &view_mains,
            MergeLanding {
                git_head: onto.as_deref().map_or(MergeGitHead::Missing, |main_oid| {
                    MergeGitHead::AsPrepared { main_oid }
                }),
                prepared_request_head_oid: &command.expected_request_head_oid,
                prepared_repository_change_version: locked.context.record.change_version,
                merged_main_oid: &main_oid,
                merged_event_id: command.merged_event_id.clone(),
                now_unix: command.now_unix,
            },
        )
        .await;
    let outcome = match decided {
        Ok(outcome) => outcome,
        Err(refusal) => {
            tx.execute_unprepared(&format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"))
                .await
                .map_err(PostgresError::from)?;
            return Err(locked.refuse(tx, refusal).await);
        }
    };
    let stack_children =
        retargeted_children(tx, &locked, &command.expected_request_head_oid).await?;
    let finished = locked
        .finish(
            tx,
            outcome,
            &command.actor_user_id,
            &main_oid,
            (&stack_children, command.now_unix),
        )
        .await?;
    Ok(NativeRequestMergeMutation {
        request: finished.request,
        committed_zones,
        main_oid,
        stopped_auto_merges: finished.stopped_auto_merges,
    })
}

async fn retargeted_children(
    tx: &DatabaseTransaction,
    locked: &LockedMerge,
    merged_head_oid: &str,
) -> Result<Vec<RequestStackChildFacts>, PostgresError> {
    let mut facts = Vec::new();
    for child in children(tx, &locked.request.id).await? {
        let change = child.change()?;
        let view_main = native_vcs::view_main_oid(
            tx,
            &locked.context.record.id,
            &locked.context.views,
            &child.view,
        )
        .await?;
        facts.push(RequestStackChildFacts {
            parent_head_oid: merged_head_oid.to_string(),
            request_id: child.id.clone(),
            head_oid: change.head_oid.clone(),
            base_version: change.base_version,
            parent_contains_pin: true,
            main_contains_pin: true,
            contained_main_oid: view_main.clone(),
            accepted_view_main_oid: view_main,
            contained_main_descends_from_ancestor: true,
        });
    }
    Ok(facts)
}
