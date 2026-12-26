use super::{anchored, blob_packs, plan_main_of, total_bytes};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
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
    blob_packs::prepare(state, repo, wanted, times).await
}
