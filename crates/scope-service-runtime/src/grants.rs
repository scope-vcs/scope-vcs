use axum::http::{HeaderMap, header::AUTHORIZATION};

#[derive(Debug, PartialEq, Eq)]
pub enum BearerError {
    Missing,
    Malformed,
}

pub fn bearer_token(headers: &HeaderMap) -> Result<&str, BearerError> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or(BearerError::Missing)?
        .strip_prefix("Bearer ")
        .filter(|token| !token.trim().is_empty())
        .ok_or(BearerError::Malformed)
}
