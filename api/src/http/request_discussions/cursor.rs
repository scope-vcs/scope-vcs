use crate::error::ApiError;

#[derive(Debug)]
pub(super) struct DiscussionCursor {
    pub(super) snapshot_version: u64,
    pub(super) position: u64,
    pub(super) id: String,
}

pub(super) fn parse_discussion_cursor(value: &str) -> Result<DiscussionCursor, ApiError> {
    let mut parts = value.splitn(3, ':');
    let snapshot_version = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?;
    let position = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?;
    let id = parts
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?
        .to_string();
    Ok(DiscussionCursor {
        snapshot_version,
        position,
        id,
    })
}

pub(super) fn encode_discussion_cursor(snapshot_version: u64, position: u64, id: &str) -> String {
    format!("{snapshot_version}:{position}:{id}")
}
