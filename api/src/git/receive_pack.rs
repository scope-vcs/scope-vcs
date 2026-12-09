use crate::{
    error::ApiError,
    git::http_backend::{CgiResponse, git_receive_pack_streaming},
    state::AppState,
};
use axum::body::Body;
use std::path::Path as FsPath;

pub(super) struct ReceivePackRun<'a> {
    pub(super) staging_repo: &'a FsPath,
    pub(super) content_length: Option<u64>,
    pub(super) max_bytes: usize,
    pub(super) content_type: Option<String>,
    pub(super) remote_user: &'a str,
}

pub(super) async fn receive_pack(
    state: &AppState,
    run: ReceivePackRun<'_>,
    body: Body,
) -> Result<CgiResponse, ApiError> {
    let clock = state.runtime_budgets.git_transfer_limits().start();
    git_receive_pack_streaming(&run, body, clock).await
}
