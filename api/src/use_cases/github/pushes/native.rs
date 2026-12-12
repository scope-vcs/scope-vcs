use super::{JobFailure, publish_failure, release_merges_in_main};
use crate::{
    github::push::GitHubPushRemote,
    state::AppState,
    use_cases::request_checks::{
        best_effort_evaluate_saved_head, renew_stale_check_commits_in_background,
        retarget_tested_commit,
    },
    vcs::github_export::{self, ExportedTested},
};
use scope_domain::{
    repository::RepoRecord,
    requests::{GitHubPush, Request, RequestCheckEvaluation, RequestCheckEvaluationState},
    views::ViewId,
};
use std::path::Path;

type Claimed<'a> = (&'a GitHubPush, &'a str);

pub(super) async fn publish_main(
    state: &AppState,
    (push, claim_token): Claimed<'_>,
    record: &RepoRecord,
    full_view: &ViewId,
    remote: GitHubPushRemote,
    check: impl FnOnce() -> Result<(), JobFailure> + Send + 'static,
) -> Result<(), JobFailure> {
    let current = state.metadata.native_vcs().main_state(&record.id).await?;
    if current.map(|main| main.main_oid) != push.target_oid {
        let requests = state.metadata.requests();
        requests
            .drop_stale_github_push(&push.id, claim_token)
            .await?;
        return Err(JobFailure::Stale);
    }
    let github_repository_id = push.destination.github_repository_id;
    let mut exported = github_export::export_main(state, record, github_repository_id).await?;
    let through = exported.main_states.last().map(|(_, seq, _)| *seq);
    let mut parents = state
        .metadata
        .native_vcs()
        .github_merge_parents(
            (&record.id, &record.incarnation_id),
            github_repository_id,
            full_view.as_str(),
            through,
        )
        .await?;
    let timeout = state.runtime_budgets.git_command_timeout();
    let git_ref = push.branch.git_ref();
    let Some(exported) = crate::git::blocking::run(move || {
        remote
            .fetch_merge_parents(exported.as_ref(), &mut parents)
            .map_err(crate::error::ApiError::infrastructure_unavailable)?;
        if !parents.is_empty() {
            exported.attach_merge_parents(&parents, timeout)?;
        }
        let Some(oid) = exported.main_oid() else {
            return Ok(Ok(None));
        };
        Ok(check()
            .and_then(|()| {
                remote
                    .publish(exported.as_ref(), oid, &git_ref)
                    .map_err(publish_failure)
            })
            .map(|()| Some(exported)))
    })
    .await??
    else {
        return Ok(());
    };
    github_export::record_published(state, record, github_repository_id, exported).await?;
    release_merges_in_main(state, push, async |merged: Vec<String>| {
        let published =
            github_export::published_main_oids(state, record, github_repository_id, &merged);
        Ok(published.await?)
    })
    .await
}

pub(super) async fn push_request(
    state: &AppState,
    (push, claim_token): Claimed<'_>,
    record: &RepoRecord,
    (request, evaluation): (&Request, &RequestCheckEvaluation),
    (expected_oid, push_when_current): (
        &str,
        impl FnOnce(&Path, &str) -> Result<(), JobFailure> + Send + 'static,
    ),
) -> Result<(), JobFailure> {
    let requests = state.metadata.requests();
    let drop_stale = || requests.drop_stale_github_push(&push.id, claim_token);
    let exporting = (record, push.destination.github_repository_id);
    match github_export::export_tested(state, exporting, request, evaluation).await? {
        ExportedTested::Exported(exported, oid) if oid == expected_oid => {
            return crate::git::blocking::run(move || {
                Ok(push_when_current((*exported).as_ref(), &oid))
            })
            .await?;
        }
        ExportedTested::MainMoved => {
            drop_stale().await?;
            renew_stale_check_commits_in_background(state, &record.owner_handle, &record.name);
        }
        ExportedTested::Exported(_, oid)
            if evaluation.state == RequestCheckEvaluationState::Started =>
        {
            drop_stale().await?;
            retarget_tested_commit(state, record, evaluation, oid).await?;
        }
        ExportedTested::Exported(..) | ExportedTested::Untestable => {
            tracing::warn!(
                request_id = request.id,
                tested_oid = expected_oid,
                "a native request no longer exports to its tested commit; evaluating it again"
            );
            drop_stale().await?;
            requests
                .forget_request_check_evaluation(&request.id, &evaluation.id)
                .await?;
            best_effort_evaluate_saved_head(state, record, request).await;
        }
    }
    Err(JobFailure::Stale)
}
