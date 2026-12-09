use crate::{error::ApiError, persistence::unix_now, state::AppState};

pub(crate) async fn drain_pending_repo_storage_deletions(state: &AppState) -> Result<(), ApiError> {
    let cleanup_store = state.metadata.cleanup();
    let now_unix = unix_now()?;
    let batch = cleanup_store.repo_storage_cleanup_batch(now_unix).await?;
    cleanup_store
        .finish_repo_storage_cleanup(batch, &[], now_unix)
        .await?;
    Ok(())
}

pub(crate) async fn best_effort_drain_pending_repo_storage_deletions(state: &AppState) {
    if let Err(error) = drain_pending_repo_storage_deletions(state).await {
        tracing::warn!(?error, "failed to drain pending repo storage deletions");
    }
}
