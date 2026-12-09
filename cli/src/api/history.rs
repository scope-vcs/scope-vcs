use super::*;
use crate::api::ApiSession;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct VisibilityHistoryPage {
    pub view: ViewId,
    pub entries: Vec<HistoryEntrySummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct HistoryEntrySummary {
    pub occurred_at_unix: Option<i64>,
    pub source_id: String,
    pub kind: HistoryEntryKind,
    pub author: Option<String>,
    pub message: String,
    pub file_change_count: usize,
    pub visibility_summary: HistoryVisibilitySummary,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct HistoryVisibilitySummary {
    pub entered_count: usize,
    pub left_count: usize,
}

pub(crate) fn visibility_history(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    before: Option<&str>,
) -> anyhow::Result<VisibilityHistoryPage> {
    let mut query = vec![("feed", "visibility")];
    if let Some(before) = before {
        query.push(("before", before));
    }
    execute(
        api.request(reqwest::Method::GET, routes::repo_history(owner, repo))
            .query(&query),
        "list visibility changes".to_string(),
    )
}
