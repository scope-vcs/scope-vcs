use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use std::time::Duration;

const PROJECTION_REBUILD_INTERVAL: Duration = Duration::from_secs(1);
const PROJECTION_REBUILD_BATCH_SIZE: usize = 10;

impl BackgroundWork {
    pub(crate) fn start_projection_rebuilds(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "projection rebuild",
                cadence: Cadence::AfterPass {
                    delay: PROJECTION_REBUILD_INTERVAL,
                    wakeup: None,
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { rebuild_queued_projections(&state).await },
        );
    }
}

async fn rebuild_queued_projections(state: &AppState) -> Result<(), ApiError> {
    loop {
        let summary = state
            .metadata
            .jobs()
            .rebuild_queued_projection_read_models(PROJECTION_REBUILD_BATCH_SIZE, unix_now()?)
            .await?;
        if summary.claimed > 0 {
            tracing::info!(
                claimed = summary.claimed,
                completed = summary.completed,
                failed = summary.failed,
                "processed projection rebuilds"
            );
        }
        if summary.claimed < PROJECTION_REBUILD_BATCH_SIZE {
            return Ok(());
        }
    }
}
