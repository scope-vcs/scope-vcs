use super::{
    ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence, LockedMerge, MergeClaim, MergeLanding,
    RejectedMerge,
};
use crate::{
    db::{
        NativeCommit, RequestStackChildFacts, RequestStore,
        locks::{RepositoryLock, lock_repository},
        native_vcs,
        request_stack::children,
        request_transaction::alternatives,
    },
    error::PostgresError,
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{RequestBase, RequestLifecycleMutation, StoppedAutoMergeIntent},
    views::ZoneId,
};
use scope_vcs::{CommittedZone, native_empty_main_oid};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct NativeRequestMergeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub merged_event_id: String,
    pub expected_request_head_oid: String,
    pub expected_alternative_revision_ids: Vec<String>,
    pub expected_auto_merge: Option<ExpectedRequestAutoMerge>,
    pub expected_merge_evidence: ExpectedRequestMergeEvidence,
    pub prepared_repository_change_version: u64,
    pub commit: NativeCommit,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct NativeRequestMergeMutation {
    pub request: RequestLifecycleMutation,
    pub committed_zones: BTreeMap<ZoneId, CommittedZone>,
    pub merger: MergerView,
    pub stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
}

#[derive(Clone, Debug)]
pub struct MergerView {
    pub repository: RepositoryAccessContext,
    pub main_oid: String,
}

const SAVEPOINT: &str = "native_request_merge";

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "merge_native_request"))]
    pub async fn merge_native_request(
        &self,
        command: NativeRequestMergeCommand,
    ) -> Result<NativeRequestMergeMutation, RejectedMerge> {
        let repo_id = command.commit.repo_id.clone();
        let tx = self.db.begin().await.map_err(PostgresError::from)?;
        lock_repository(&tx, &repo_id, RepositoryLock::MainWrite).await?;
        alternatives::lock_graphs(&tx, &repo_id, &command.request_id, true).await?;
        match merge_in(&tx, &repo_id, &command).await {
            Ok(merged) => {
                tx.commit().await.map_err(PostgresError::from)?;
                Ok(merged)
            }
            Err(rejected) if rejected.auto_merge_stop.is_some() => {
                tx.commit().await.map_err(PostgresError::from)?;
                Err(rejected)
            }
            Err(rejected) => Err(rejected),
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
    let onto = native_vcs::main_oid(tx, repo_id, None)
        .await?
        .unwrap_or_else(|| native_empty_main_oid(&locked.context.record.incarnation_id));
    let view_mains = if locked.reads_view_main() {
        native_vcs::view_mains(tx, repo_id, &locked.context.views).await?
    } else {
        Default::default()
    };
    tx.execute_unprepared(&format!("SAVEPOINT {SAVEPOINT}"))
        .await
        .map_err(PostgresError::from)?;
    let committed_zones = native_vcs::commit_in(tx, &command.commit).await?;
    if committed_zones.is_empty() {
        native_vcs::advance_main(tx, repo_id, command.now_unix).await?;
    }
    let main_oid = native_vcs::main_oid(tx, repo_id, None)
        .await?
        .ok_or_else(|| PostgresError::conflict("native main is empty after the merge"))?;
    let decided = locked
        .decide(
            tx,
            &claim,
            &view_mains,
            MergeLanding {
                onto_main_oid: &onto,
                prepared_request_head_oid: &command.expected_request_head_oid,
                prepared_repository_change_version: command.prepared_repository_change_version,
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
    let merger = merger_view(tx, &locked).await?;
    let finished = locked
        .finish(
            tx,
            outcome,
            &main_oid,
            &command.expected_alternative_revision_ids,
            (&stack_children, command.now_unix),
        )
        .await?;
    Ok(NativeRequestMergeMutation {
        request: finished.request,
        committed_zones,
        merger,
        stopped_auto_merges: finished.stopped_auto_merges,
    })
}

async fn merger_view(
    tx: &DatabaseTransaction,
    locked: &LockedMerge,
) -> Result<MergerView, PostgresError> {
    let repository = &locked.context;
    let reader = repository.access.required_reader_view()?;
    let main_oid = native_vcs::view_main_oid(tx, &repository.record.id, &repository.views, reader)
        .await?
        .unwrap_or_else(|| native_empty_main_oid(&repository.record.incarnation_id));
    Ok(MergerView {
        repository: repository.clone(),
        main_oid,
    })
}

async fn retargeted_children(
    tx: &DatabaseTransaction,
    locked: &LockedMerge,
    merged_head_oid: &str,
) -> Result<Vec<RequestStackChildFacts>, PostgresError> {
    let repo_id = &locked.context.record.id;
    let merged = native_vcs::latest_request_revision(tx, &locked.request.id)
        .await?
        .ok_or_else(|| PostgresError::conflict("merged request has no native revision"))?;
    let mut facts = Vec::new();
    for child in children(tx, &locked.request.id).await? {
        let change = child.change()?;
        let RequestBase::Request { revision_id, .. } = &change.base else {
            continue;
        };
        let exact = *revision_id == merged.revision_id;
        let contained =
            exact || native_vcs::lineage_contains(tx, &locked.request.id, revision_id).await?;
        let view_main =
            native_vcs::view_main_oid(tx, repo_id, &locked.context.views, &child.view).await?;
        facts.push(RequestStackChildFacts {
            parent_head_oid: merged_head_oid.to_string(),
            request_id: child.id.clone(),
            head_oid: change.head_oid.clone(),
            base_version: change.base_version,
            parent_contains_pin: contained,
            main_contains_pin: contained,
            contained_main_oid: view_main.clone().filter(|_| exact),
            accepted_view_main_oid: view_main,
            contained_main_descends_from_ancestor: exact,
        });
    }
    Ok(facts)
}
