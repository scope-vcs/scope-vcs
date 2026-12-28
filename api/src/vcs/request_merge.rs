use super::{
    access::{NativeRepo, NativeWriter},
    compaction,
    keyed_locks::KeyedLocks,
    merge::{MERGE_ATTEMPTS, MergeInput, Planned, native_commit, plan_commit},
    objects::Uploads,
    rebuild, storage, write,
    write::notify_repo_change,
};
use crate::{
    after_commit::AfterCommit, error::ApiError, repo_events::RepoChangeReason, state::AppState,
    use_cases::request_merge::RequestMergeFailure,
};
use scope_domain::{repository::access::RepositoryAccessContext, requests::Request};
use scope_postgres::{
    db::{ExpectedRequestAutoMerge, MergerView, NativeRequestMergeCommand},
    error::{PostgresError, PostgresErrorKind},
};
use scope_product_analytics::ProductEvent;
use scope_vcs::{MergeConflict, WriteTarget};
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex;

pub(crate) struct NativeMergeCommand<'a> {
    pub(crate) request: &'a Request,
    pub(crate) actor_user_id: &'a str,
    pub(crate) expected_alternative_revision_ids: Vec<String>,
    pub(crate) expected_auto_merge: Option<ExpectedRequestAutoMerge>,
    pub(crate) merged_event_id: String,
    pub(crate) analytics_event: ProductEvent,
}

pub(crate) struct MergeAttempts(usize);

impl Default for MergeAttempts {
    fn default() -> Self {
        Self(MERGE_ATTEMPTS)
    }
}

impl MergeAttempts {
    #[cfg(test)]
    pub(crate) fn exhausted() -> Self {
        Self(0)
    }

    pub(crate) fn remain(&self) -> bool {
        self.0 > 0
    }

    fn take(&mut self) -> bool {
        let remained = self.remain();
        self.0 = self.0.saturating_sub(1);
        remained
    }
}

fn conflict(conflicts: &[MergeConflict]) -> RequestMergeFailure {
    let paths = conflicts
        .iter()
        .map(|conflict| conflict.path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    RequestMergeFailure::MergeConflict(ApiError::conflict(format!(
        "request conflicts with main at {paths}; run scope request restack on its branch to resolve"
    )))
}

pub(super) fn validate_zone_ops(
    config: &scope_domain::repo_config::RepoConfig,
    view: &scope_domain::views::ViewId,
    zone_ops: &write::ZoneOps,
) -> Result<(), ApiError> {
    let ops = zone_ops.values().flatten().cloned().collect::<Vec<_>>();
    if write::zone_ops(config, view, &ops)? != *zone_ops {
        return Err(ApiError::conflict(
            "repository visibility changed since this revision was pushed; push a new revision",
        ));
    }
    Ok(())
}

pub(crate) async fn merge_request(
    state: &AppState,
    context: &RepositoryAccessContext,
    command: NativeMergeCommand<'_>,
    attempts: &mut MergeAttempts,
) -> Result<(Request, MergerView), RequestMergeFailure> {
    let request = command.request;
    let change = request.change().map_err(ApiError::from)?;
    let revision = state
        .metadata
        .native_vcs()
        .latest_request_revision(&request.id)
        .await?
        .filter(|revision| revision.head_oid == change.head_oid)
        .ok_or_else(|| ApiError::conflict("request has no pushed revision to merge"))?;
    let evidence = state
        .metadata
        .requests()
        .request_merge_evidence(
            &request.id,
            &change.head_oid,
            change.base_version,
            change.base.review_base_oid(),
        )
        .await?;
    let policy = state
        .metadata
        .repositories()
        .repository_policy_config(context)
        .await?;
    let repo = NativeRepo::from_record(&context.record, policy.repo_config, context.views.full());
    rebuild::ensure_current_policy(state, &repo).await?;
    validate_zone_ops(&repo.repo_config, &request.view, &revision.zone_ops)
        .map_err(RequestMergeFailure::Settled)?;
    let writer = NativeWriter {
        repo,
        author_id: command.actor_user_id.to_string(),
        main_target: WriteTarget::Main,
    };
    let message = format!("Merge request {}", request.title);
    let (uploads, staged) = (Uploads::default(), storage::StagedObjects::default());
    let input = MergeInput {
        writer: &writer,
        zone_ops: &revision.zone_ops,
        uploads: &uploads,
        staged: &staged,
        base_zone_seqs: &revision.base_zone_seqs,
        base_overlay: Some(&revision.base_ops),
        message: &message,
    };
    let turn = merge_turn(&writer.repo.repo_id);
    let _turn = turn.lock().await;
    while attempts.take() {
        let prepared = change_version(state, &writer.repo.repo_id).await?;
        let (commit, merged_slabs) = match plan_commit(state, &input).await? {
            Planned::Conflicted(conflicts) => return Err(conflict(&conflicts)),
            Planned::Unchanged => (
                native_commit(&input, Vec::new(), Default::default())?,
                Vec::new(),
            ),
            Planned::Ready(ready) => (ready.commit, ready.merged_slabs),
        };
        let merged = state
            .metadata
            .requests()
            .merge_native_request(NativeRequestMergeCommand {
                request_id: request.id.clone(),
                actor_user_id: command.actor_user_id.to_string(),
                merged_event_id: command.merged_event_id.clone(),
                expected_request_head_oid: change.head_oid.clone(),
                expected_alternative_revision_ids: command
                    .expected_alternative_revision_ids
                    .clone(),
                expected_auto_merge: command.expected_auto_merge.clone(),
                expected_merge_evidence: evidence.clone(),
                prepared_repository_change_version: prepared,
                commit,
                now_unix: crate::persistence::unix_now()?,
            })
            .await;
        let rejection = match merged {
            Ok(merged) => {
                notify_repo_change(state, &writer.repo, RepoChangeReason::RequestMerged).await;
                compaction::schedule(state, &writer.repo, &merged.committed_zones);
                state.after_commit([AfterCommit::Analytics(command.analytics_event)]);
                if merged.committed_zones.is_empty() {
                    state.after_commit([AfterCommit::request_summary(
                        &context.incarnation(),
                        RepoChangeReason::RequestMerged,
                    )]);
                }
                crate::use_cases::request_auto_merge::after_auto_merges_stopped(
                    state,
                    merged.stopped_auto_merges,
                );
                return Ok((merged.request.request, merged.merger));
            }
            Err(rejection) => rejection,
        };
        storage::discard_unless_ambiguous(state, &merged_slabs, &rejection.error).await;
        let stopped = rejection.auto_merge_stop.is_some();
        crate::use_cases::request_auto_merge::after_auto_merges_stopped(
            state,
            rejection.auto_merge_stop,
        );
        if stopped || !attempts.remain() {
            return Err(RequestMergeFailure::Settled(rejection.error.into()));
        }
        if !main_moved(state, &writer.repo.repo_id, prepared, &rejection.error).await? {
            return Err(rejection.error.into());
        }
        tracing::debug!(error = %rejection.error, "native request merge raced main; retrying");
    }
    Err(RequestMergeFailure::Settled(ApiError::conflict(
        "main kept moving during the merge; retry",
    )))
}

fn merge_turn(repo_id: &str) -> Arc<Mutex<()>> {
    static TURNS: OnceLock<KeyedLocks> = OnceLock::new();
    TURNS.get_or_init(KeyedLocks::default).get(repo_id)
}

async fn change_version(state: &AppState, repo_id: &str) -> Result<u64, ApiError> {
    state
        .metadata
        .native_vcs()
        .repository_change_version(repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found("repository not found"))
}

async fn main_moved(
    state: &AppState,
    repo_id: &str,
    prepared: u64,
    error: &PostgresError,
) -> Result<bool, ApiError> {
    Ok(error.kind == PostgresErrorKind::RepositoryMoved
        || (error.kind == PostgresErrorKind::Conflict
            && change_version(state, repo_id).await? != prepared))
}
