use super::{
    access::{NativeRepo, NativeWriter},
    compaction,
    merge::{MERGE_ATTEMPTS, MergeInput, Planned, native_commit, plan_commit, retries},
    objects::Uploads,
    paths, rebuild, storage,
    write::notify_repo_change,
};
use crate::{
    after_commit::AfterCommit, error::ApiError, repo_events::RepoChangeReason, state::AppState,
    use_cases::request_merge::RequestMergeFailure,
};
use scope_domain::{repository::access::RepositoryAccessContext, requests::Request};
use scope_postgres::db::{ExpectedRequestAutoMerge, NativeRequestMergeCommand};
use scope_product_analytics::ProductEvent;
use scope_vcs::MergeConflict;

pub(crate) struct NativeMergeCommand<'a> {
    pub(crate) request: &'a Request,
    pub(crate) actor_user_id: &'a str,
    pub(crate) expected_auto_merge: Option<ExpectedRequestAutoMerge>,
    pub(crate) merged_event_id: String,
    pub(crate) analytics_event: ProductEvent,
}

fn conflict(conflicts: &[MergeConflict]) -> RequestMergeFailure {
    let paths = conflicts
        .iter()
        .map(|conflict| conflict.path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    RequestMergeFailure::MergeConflict(ApiError::conflict(format!(
        "request conflicts with main at {paths}; sync, resolve, and push a new revision"
    )))
}

pub(crate) async fn merge_request(
    state: &AppState,
    context: &RepositoryAccessContext,
    command: NativeMergeCommand<'_>,
) -> Result<Request, RequestMergeFailure> {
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
    let repo = NativeRepo::new(
        context.record.id.clone(),
        context.record.incarnation_id.clone(),
        policy.repo_config,
        context.views.full(),
    );
    rebuild::ensure_current_policy(state, &repo).await?;
    let ops = revision
        .zone_ops
        .values()
        .flatten()
        .cloned()
        .collect::<Vec<_>>();
    if paths::zone_ops(&repo.repo_config, &request.view, &ops)? != revision.zone_ops {
        return Err(ApiError::conflict(
            "repository visibility changed since this revision was pushed; push a new revision",
        )
        .into());
    }
    let writer = NativeWriter {
        repo,
        author_id: command.actor_user_id.to_string(),
    };
    let message = format!("Merge request {}", request.title);
    let (uploads, staged) = (Uploads::default(), storage::StagedObjects::default());
    let input = MergeInput {
        writer: &writer,
        zone_ops: &revision.zone_ops,
        uploads: &uploads,
        staged: &staged,
        base_zone_seqs: &revision.base_zone_seqs,
        message: &message,
    };
    for attempt in 1..=MERGE_ATTEMPTS {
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
                expected_auto_merge: command.expected_auto_merge.clone(),
                expected_merge_evidence: evidence.clone(),
                commit,
                now_unix: crate::persistence::unix_now()?,
            })
            .await;
        let rejection = match merged {
            Ok(merged) => {
                notify_repo_change(state, &writer.repo, RepoChangeReason::RequestMerged).await;
                compaction::schedule(state, &writer.repo, &merged.committed_zones);
                state.after_commit([
                    AfterCommit::Analytics(command.analytics_event),
                    AfterCommit::request_summary(
                        &context.incarnation(),
                        RepoChangeReason::RequestMerged,
                    ),
                ]);
                crate::use_cases::request_auto_merge::after_auto_merges_stopped(
                    state,
                    merged.stopped_auto_merges,
                );
                return Ok(merged.request.request);
            }
            Err(rejection) => rejection,
        };
        storage::discard_unless_ambiguous(state, &merged_slabs, &rejection.error).await;
        let stopped = rejection.stopped_auto_merge.is_some();
        crate::use_cases::request_auto_merge::after_auto_merges_stopped(
            state,
            rejection.stopped_auto_merge,
        );
        if stopped || !retries(&rejection.error, attempt) {
            return Err(rejection.error.into());
        }
        tracing::debug!(error = %rejection.error, attempt, "native request merge raced main; retrying");
    }
    Err(ApiError::conflict("main kept moving during the merge; retry").into())
}
