use crate::{
    http::responses::ReviewFileContentResponse,
    use_cases::request_diff_file::MAX_RENDERED_TEXT_BYTES,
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
