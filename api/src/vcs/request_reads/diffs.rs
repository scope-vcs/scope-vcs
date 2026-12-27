use super::{
    Reader, RevisionChange, range_changes, relative, request_change, revision_not_recorded,
};
use crate::{
    error::ApiError,
    http::{file_diffs::binary_content_response, responses::ReviewFileContentResponse},
    state::AppState,
    use_cases::request_revision_list::{
        MAX_RENDERED_TEXT_BYTES, MAX_REQUEST_INSPECTION_PATHS, RequestDiffRange,
    },
};
use scope_api_contract::{RequestFileDiffPageResponse, ReviewFileDiffResponse};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestRevision},
};
use scope_postgres::db::RepositoryReadPolicy;
use scope_vcs::ZoneEntry;
use std::{collections::BTreeMap, ops::Bound};

const MAX_DIFF_PAGE_TEXT_BYTES: u64 = MAX_RENDERED_TEXT_BYTES as u64;
const MAX_DIFF_PAGE_FILES: usize = 200;

impl Reader<'_> {
    pub(super) async fn diffs(
        &self,
        changes: &[&RevisionChange],
    ) -> Result<Vec<ReviewFileDiffResponse>, ApiError> {
        let entries = changes
            .iter()
            .flat_map(|change| [&change.old, &change.new])
            .flatten()
            .collect::<Vec<_>>();
        let texts = self
            .texts(entries.into_iter(), 2 * MAX_RENDERED_TEXT_BYTES as u64)
            .await?;
        let content = |entry: &Option<ZoneEntry>| {
            entry
                .as_ref()
                .map(|entry| match texts.get(&entry.object_id) {
                    Some(Some(text)) if entry.size_bytes <= MAX_RENDERED_TEXT_BYTES as u64 => {
                        ReviewFileContentResponse::Text {
                            text: text.to_string(),
                        }
                    }
                    _ => binary_content_response(&entry.object_id.to_hex(), entry.size_bytes),
                })
        };
        Ok(changes
            .iter()
            .map(|change| {
                let file = request_change(change);
                ReviewFileDiffResponse {
                    path: file.path,
                    old_path: None,
                    kind: file.kind.into(),
                    old_mode: file.old_mode,
                    new_mode: file.new_mode,
                    old_content: content(&change.old),
                    new_content: content(&change.new),
                    patch: None,
                }
            })
            .collect())
    }
}

pub(crate) async fn diff_page(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (request, revision): (&Request, &RequestRevision),
    range: RequestDiffRange,
    after: Option<ScopePath>,
) -> Result<RequestFileDiffPageResponse, ApiError> {
    let reader = Reader::open(state, policy, request)?;
    reader
        .unchanged(page_after(&reader, revision, range, after))
        .await
}

async fn page_after(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    range: RequestDiffRange,
    after: Option<ScopePath>,
) -> Result<RequestFileDiffPageResponse, ApiError> {
    let changes = range_changes(reader, revision, &range, None)
        .await?
        .ok_or_else(revision_not_recorded)?;
    let (page, next_after) = page_of(&changes, after.as_ref());
    Ok(RequestFileDiffPageResponse {
        files: reader.diffs(&page).await?,
        next_after,
    })
}

fn page_of<'c>(
    changes: &'c [RevisionChange],
    after: Option<&ScopePath>,
) -> (Vec<&'c RevisionChange>, Option<String>) {
    let mut by_path = BTreeMap::new();
    for change in changes.iter().take(MAX_REQUEST_INSPECTION_PATHS) {
        by_path.entry(&change.path).or_insert(change);
    }
    let start = after.map_or(Bound::Unbounded, Bound::Excluded);
    let mut remaining = by_path
        .range::<ScopePath, _>((start, Bound::Unbounded))
        .map(|(_, change)| *change)
        .peekable();
    let mut page: Vec<&RevisionChange> = Vec::new();
    let mut bytes = 0;
    while let Some(change) = remaining.next_if(|change| {
        page.is_empty()
            || (page.len() < MAX_DIFF_PAGE_FILES
                && bytes + text_bytes(change) <= MAX_DIFF_PAGE_TEXT_BYTES)
    }) {
        bytes += text_bytes(change);
        page.push(change);
    }
    let next_after = match page.last() {
        Some(last) if remaining.peek().is_some() => Some(relative(&last.path)),
        _ => None,
    };
    (page, next_after)
}

fn text_bytes(change: &RevisionChange) -> u64 {
    [&change.old, &change.new]
        .into_iter()
        .flatten()
        .map(|entry| entry.size_bytes)
        .filter(|bytes| *bytes <= MAX_RENDERED_TEXT_BYTES as u64)
        .sum()
}
