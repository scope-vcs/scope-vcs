use super::{ToolError, query, request_path, required};
use crate::{
    auth::Viewer,
    error::ApiError,
    http::{
        file_diffs::formatted_file_diff, request_review::get_request_revision_file_diffs,
        responses::ReviewFileDiffFormat,
    },
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};

const PAGE_BYTES: usize = 48 * 1024;

#[derive(Deserialize)]
struct Format {
    format: Option<ReviewFileDiffFormat>,
}

pub(super) async fn every_file(
    state: State<AppState>,
    viewer: Viewer,
    args: &Value,
) -> Result<Value, ToolError> {
    let (owner, repo, request) = request_path(args)?;
    let revision = required(args, "revision")?;
    let Query(Format { format }) = query(args)?;
    let format = format.unwrap_or(ReviewFileDiffFormat::Hunks);
    let path = Path((owner, repo, request, revision));
    let Json(page) = get_request_revision_file_diffs(state, path, query(args)?, viewer).await?;
    let mut files = Vec::new();
    let mut bytes = 0;
    let mut last = None;
    for diff in page.files {
        let path = diff.path.clone();
        let diff = formatted_file_diff(diff, Some(format)).await?;
        let diff = serde_json::to_value(diff).map_err(ApiError::internal)?;
        bytes += diff.to_string().len();
        if bytes > PAGE_BYTES && last.is_some() {
            return Ok(json!({ "files": files, "next_after": last }));
        }
        files.push(diff);
        last = Some(path);
    }
    Ok(json!({ "files": files, "next_after": page.next_after }))
}
