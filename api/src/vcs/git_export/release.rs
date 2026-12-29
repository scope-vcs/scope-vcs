use super::{History, anchored, blob_packs, plan_main_of, total_bytes};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{access::NativeRepo, git_bridge::NativeGitPusher},
};
use std::time::Instant;

const MAX_PREPARED_BYTES: u64 = 128 * 1024 * 1024;

pub(in crate::vcs) async fn prepare_main(
    state: &AppState,
    repo: &NativeRepo,
    times: (Instant, Instant),
) -> Result<(), ApiError> {
    let anchors = anchored::current_anchors(state, repo).await?;
    let (_, plan) = plan_main_of(state, repo, &anchors).await?;
    let wanted = plan.sizes();
    if total_bytes(wanted.values()) > MAX_PREPARED_BYTES {
        return Ok(());
    }
    blob_packs::prepare(state, repo, (wanted, plan.names()), times).await
}

pub(crate) fn prepare_first_copy(state: &AppState, pusher: &NativeGitPusher) {
    let (state, repo) = (state.clone(), pusher.repo.clone());
    tokio::spawn(async move {
        let copied = async {
            let _permit = state.runtime_budgets.admit_first_git_copy().await?;
            anchored::export_recorded(&state, &repo, &[], History::Recent(&[])).await
        };
        if let Err(error) = copied.await {
            tracing::warn!(
                error = error.operator_diagnostic(),
                repo_id = repo.repo_id,
                "the next Git command builds this new repository's first copy"
            );
        }
    });
}
