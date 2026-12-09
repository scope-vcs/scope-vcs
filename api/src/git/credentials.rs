use crate::{
    auth::scope::require_scope_user, config::CLI_SESSION_TOKEN_PREFIX, error::ApiError,
    persistence::unix_now, state::AppState,
};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use scope_domain::account::UserAccount;

pub(crate) async fn git_read_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserAccount, ApiError> {
    let Some(value) = headers.get(AUTHORIZATION) else {
        return Err(ApiError::unauthorized("Git credentials required"));
    };
    let value = value
        .to_str()
        .map_err(|_| ApiError::unauthorized("invalid authorization header"))?;

    if let Some(encoded) = value.strip_prefix("Basic ") {
        let (username, password) = basic_auth_parts(encoded)?;
        let token = password.trim();
        if username.trim() != "scope" || !token.starts_with(CLI_SESSION_TOKEN_PREFIX) {
            return Err(invalid_git_credentials());
        }
        return state
            .cli_auth()
            .verify_session_token(token, unix_now()?)
            .await
            .map_err(git_credential_error);
    }

    require_scope_user(state, headers)
        .await
        .map_err(git_credential_error)
}

fn basic_auth_parts(encoded: &str) -> Result<(String, String), ApiError> {
    let decoded = BASE64
        .decode(encoded.trim())
        .map_err(|_| ApiError::unauthorized("invalid basic authorization"))?;
    let decoded = String::from_utf8(decoded)
        .map_err(|_| ApiError::unauthorized("invalid basic authorization"))?;
    let (username, password) = decoded.split_once(':').unwrap_or((decoded.as_str(), ""));
    Ok((username.to_string(), password.to_string()))
}

fn invalid_git_credentials() -> ApiError {
    ApiError::unauthorized("invalid Git credentials")
}

fn git_credential_error(error: ApiError) -> ApiError {
    if error.status() == StatusCode::UNAUTHORIZED {
        invalid_git_credentials()
    } else {
        error
    }
}
