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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn bearer_token_requires_a_non_empty_bearer_credential() {
        let mut headers = HeaderMap::new();
        assert_eq!(bearer_token(&headers), Err(BearerError::Missing));
        for malformed in ["Basic abc", "Bearer ", "Bearer   "] {
            headers.insert(AUTHORIZATION, HeaderValue::from_static(malformed));
            assert_eq!(bearer_token(&headers), Err(BearerError::Malformed));
        }
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer grant"));
        assert_eq!(bearer_token(&headers), Ok("grant"));
    }
}
