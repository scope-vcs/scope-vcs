use crate::{
    error::ApiError,
    http::responses::{
        ReviewFileContentResponse, ReviewFileDiffFormat, ReviewFileDiffResponse,
        ReviewFilePatchResponse, ReviewTextMetricsResponse,
    },
    use_cases::request_revision_list::MAX_RENDERED_TEXT_BYTES,
};

const INLINE_COMPARISON_BYTES: usize = 128 * 1024;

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

pub(crate) async fn formatted_file_diff(
    diff: ReviewFileDiffResponse,
    format: Option<ReviewFileDiffFormat>,
) -> Result<ReviewFileDiffResponse, ApiError> {
    if format.unwrap_or_default() != ReviewFileDiffFormat::Hunks {
        return Ok(diff);
    }
    if text_bytes(&diff.old_content) + text_bytes(&diff.new_content) < INLINE_COMPARISON_BYTES {
        return Ok(with_hunks(diff));
    }
    tokio::task::spawn_blocking(move || with_hunks(diff))
        .await
        .map_err(ApiError::internal)
}

fn text_bytes(content: &Option<ReviewFileContentResponse>) -> usize {
    match content {
        Some(ReviewFileContentResponse::Text { text }) => text.len(),
        _ => 0,
    }
}

fn with_hunks(mut diff: ReviewFileDiffResponse) -> ReviewFileDiffResponse {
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

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::history::FileChangeKind;
    use std::{future::Future as _, pin::pin, sync::mpsc::channel, task::Poll};

    #[test]
    fn a_large_comparison_runs_off_the_async_thread() {
        let text = |line: &str| {
            let text = line.repeat(INLINE_COMPARISON_BYTES / 4);
            Some(ReviewFileContentResponse::Text { text })
        };
        let diff = ReviewFileDiffResponse {
            path: "/a.ts".into(),
            old_path: None,
            kind: FileChangeKind::Modified.into(),
            old_mode: None,
            new_mode: None,
            old_content: text("one\n"),
            new_content: text("two\n"),
            patch: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let (release, held) = channel::<()>();
        runtime.spawn_blocking(move || held.recv());

        let compared = runtime.block_on(async move {
            let mut comparison = pin!(formatted_file_diff(diff, Some(ReviewFileDiffFormat::Hunks)));
            std::future::poll_fn(|context| {
                assert!(comparison.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            drop(release);
            comparison.await
        });
        let patch = compared
            .unwrap_or_else(|_| panic!("comparison failed"))
            .patch;
        let unified = patch.unwrap().unified;
        assert!(unified.contains("\n-one\n") && unified.contains("\n+two\n"));
    }
}
