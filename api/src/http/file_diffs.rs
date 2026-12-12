use crate::{
    http::responses::{
        ReviewFileContentResponse, ReviewFileDiffFormat, ReviewFileDiffResponse,
        ReviewFilePatchResponse, ReviewTextMetricsResponse,
    },
    use_cases::request_revision_list::MAX_RENDERED_TEXT_BYTES,
};

pub(crate) fn review_content_response_for_bytes(
    oid: &str,
    bytes: &[u8],
) -> ReviewFileContentResponse {
    if bytes.len() <= MAX_RENDERED_TEXT_BYTES
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return ReviewFileContentResponse::Text {
            text: text.to_string(),
        };
    }

    ReviewFileContentResponse::Binary {
        oid: oid.to_string(),
        size_bytes: bytes.len() as u64,
    }
}

pub(crate) fn binary_content_response(oid: &str, size_bytes: u64) -> ReviewFileContentResponse {
    ReviewFileContentResponse::Binary {
        oid: oid.to_string(),
        size_bytes,
    }
}

pub(crate) fn formatted_file_diff(
    mut diff: ReviewFileDiffResponse,
    format: Option<ReviewFileDiffFormat>,
) -> ReviewFileDiffResponse {
    if format.unwrap_or_default() != ReviewFileDiffFormat::Hunks {
        return diff;
    }
    let (Some(old), Some(new)) = (text_side(&diff.old_content), text_side(&diff.new_content))
    else {
        return diff;
    };
    let metrics = |text: Option<&str>| {
        let metrics = scope_vcs::text_metrics(text.unwrap_or_default());
        ReviewTextMetricsResponse {
            bytes: metrics.bytes,
            lines: metrics.lines,
            max_line_bytes: metrics.max_line_bytes,
        }
    };
    let patch = ReviewFilePatchResponse {
        unified: scope_vcs::unified_diff(
            &diff.path,
            old,
            new,
            scope_vcs::UNIFIED_DIFF_CONTEXT_LINES,
        ),
        old_text: metrics(old),
        new_text: metrics(new),
    };
    diff.patch = Some(patch);
    diff.old_content = None;
    diff.new_content = None;
    diff
}

fn text_side(content: &Option<ReviewFileContentResponse>) -> Option<Option<&str>> {
    match content {
        None => Some(None),
        Some(ReviewFileContentResponse::Text { text }) => Some(Some(text.as_str())),
        Some(ReviewFileContentResponse::Binary { .. }) => None,
    }
}
