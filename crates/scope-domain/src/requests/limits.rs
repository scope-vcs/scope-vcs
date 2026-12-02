use crate::error::DomainError;

pub const REQUEST_ACTIVITY_PAGE_MAX_EVENTS: usize = 50;
pub const REQUEST_DISCUSSION_BODY_MAX_BYTES: usize = 64 * 1024;
pub const REQUEST_DISCUSSION_CLIENT_ID_MAX_BYTES: usize = 128;
pub const REQUEST_DESCRIPTION_MAX_BYTES: usize = 256 * 1024;
pub const REQUEST_ASK_TEXT_MAX_BYTES: usize = 256 * 1024;
pub const REQUEST_LIST_DEFAULT_PAGE_SIZE: usize = 50;
pub const REQUEST_LIST_MAX_PAGE_SIZE: usize = 100;
pub const REQUEST_TITLE_MAX_BYTES: usize = 256;
pub const PUBLIC_WORKING_REQUEST_LIMIT: usize = 3;
pub const PUBLIC_OPEN_ASK_LIMIT: usize = 3;

pub(crate) fn validate_required(label: &str, value: &str) -> Result<(), DomainError> {
    if value.trim().is_empty() {
        return Err(DomainError::invalid_input(format!("{label} is required")));
    }
    Ok(())
}

pub(crate) fn validate_git_oid(label: &str, value: &str) -> Result<(), DomainError> {
    if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DomainError::invalid_input(format!(
            "{label} must be a SHA-1 hex digest"
        )));
    }
    Ok(())
}

pub(crate) fn validate_body_size(
    label: &str,
    value: &str,
    max_bytes: usize,
) -> Result<(), DomainError> {
    if value.len() > max_bytes {
        return Err(DomainError::invalid_input(format!(
            "{label} exceeds {max_bytes} bytes"
        )));
    }
    Ok(())
}
