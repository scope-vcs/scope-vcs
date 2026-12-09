use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use scope_postgres::{
    db::cleanup_queue::types::{SourceBlobCleanupBatch, SourceBlobCleanupDecision},
    job_trace,
};
use scope_storage::object_key;
use std::{collections::BTreeMap, time::Duration};
use tracing::Instrument as _;

const SOURCE_BLOB_CLEANUP_INTERVAL: Duration = Duration::from_secs(1);

impl BackgroundWork {
    pub(crate) fn start_source_blob_cleanup(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "orphan object cleanup",
                cadence: Cadence::AfterPass {
                    delay: SOURCE_BLOB_CLEANUP_INTERVAL,
                    wakeup: None,
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { drain_orphan_objects(&state).await },
        );
    }
}

#[derive(Default)]
struct CleanupReport {
    attempted: usize,
    deleted: usize,
    retained: usize,
}

async fn drain_orphan_objects(state: &AppState) -> Result<(), ApiError> {
    let now_unix = unix_now()?;
    let batch = state
        .metadata
        .cleanup()
        .source_blob_cleanup_batch(now_unix)
        .await?;
    let span = if batch.pending.is_empty() {
        tracing::Span::none()
    } else {
        tracing::info_span!(
            parent: None,
            "job.source_blob_cleanup",
            otel.kind = "consumer",
            scope.job.kind = "source_blob_cleanup",
            scope.blob.count = batch.pending.len(),
        )
    };
    job_trace::link_all(&span, &batch.queued_traces);
    let report = clean_up_batch(state, batch, now_unix)
        .instrument(span)
        .await?;
    if report.attempted > 0 {
        tracing::info!(
            attempted = report.attempted,
            deleted = report.deleted,
            retained = report.retained,
            "processed orphan object jobs"
        );
    }
    Ok(())
}

async fn clean_up_batch(
    state: &AppState,
    batch: SourceBlobCleanupBatch,
    now_unix: u64,
) -> Result<CleanupReport, ApiError> {
    let cleanup = state.metadata.cleanup();
    let pending = batch
        .pending
        .iter()
        .map(|blob| (object_key(blob), blob.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut report = CleanupReport::default();
    let mut retained = Vec::new();
    for blob in pending.values() {
        let fence = state
            .metadata
            .acquire_content_ref_fence(std::slice::from_ref(&blob.content_ref))
            .await?;
        if cleanup.source_blob_cleanup_decision(&batch, blob).await?
            == SourceBlobCleanupDecision::Delete
        {
            report.attempted += 1;
            match state.object_store.delete(&object_key(blob)).await {
                Ok(()) => report.deleted += 1,
                Err(error) => {
                    tracing::warn!(
                        object_key = %object_key(blob),
                        error = %error.message,
                        "failed to delete orphan object"
                    );
                    retained.push(blob.clone());
                }
            }
        }
        fence.release().await;
    }
    report.retained = retained.len();
    cleanup
        .finish_source_blob_cleanup(batch, &retained, now_unix)
        .await?;
    Ok(report)
}
