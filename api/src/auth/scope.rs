use crate::after_commit::AfterCommit;
use crate::{
    auth::{
        cache::ClerkUserKey,
        clerk::{ClerkIdentity, bearer_token},
    },
    config::CLI_SESSION_TOKEN_PREFIX,
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use axum::http::HeaderMap;
use scope_domain::account::UserAccount;
use scope_product_analytics::{EventSource, ProductEvent};

pub(crate) async fn optional_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<UserAccount>, ApiError> {
    let Some(token) = bearer_token(headers)? else {
        return Ok(None);
    };

    if token.starts_with(CLI_SESSION_TOKEN_PREFIX) {
        return state
            .cli_auth()
            .verify_session_token(token, unix_now()?)
            .await
            .map(Some);
    }

    let identity = state.clerk.verify(token).await?;
    resolve_clerk_scope_user(state, &identity).await.map(Some)
}

pub(crate) fn caller_event_source(headers: &HeaderMap) -> EventSource {
    match bearer_token(headers).ok().flatten() {
        Some(token) if token.starts_with(CLI_SESSION_TOKEN_PREFIX) => EventSource::Cli,
        Some(_) => EventSource::Web,
        None => EventSource::Api,
    }
}

pub(crate) async fn require_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserAccount, ApiError> {
    optional_scope_user(state, headers)
        .await?
        .ok_or_else(|| ApiError::unauthorized("sign in required"))
}

pub(crate) async fn require_clerk_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserAccount, ApiError> {
    let identity = require_clerk_identity(state, headers).await?;
    resolve_clerk_scope_user(state, &identity).await
}

pub(crate) async fn require_reconciled_clerk_scope_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<UserAccount, ApiError> {
    let identity = require_clerk_identity(state, headers).await?;
    reconcile_clerk_scope_user(state, &identity).await
}

async fn reconcile_clerk_scope_user(
    state: &AppState,
    identity: &ClerkIdentity,
) -> Result<UserAccount, ApiError> {
    let resolution = state.metadata.auth().resolve_clerk_user(identity).await?;
    state.auth_cache.forget_user(
        &resolution.user.id,
        std::slice::from_ref(&resolution.user.email),
    );
    if resolution.created {
        state.after_commit([AfterCommit::Analytics(ProductEvent::account_created(
            &resolution.user.id,
        ))]);
    }
    Ok(resolution.user)
}

pub(crate) async fn require_clerk_identity(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ClerkIdentity, ApiError> {
    let token = bearer_token(headers)?.ok_or_else(|| ApiError::unauthorized("sign in required"))?;
    if token.starts_with(CLI_SESSION_TOKEN_PREFIX) {
        return Err(ApiError::unauthorized("Clerk auth required"));
    }
    state.clerk.verify(token).await
}

async fn resolve_clerk_scope_user(
    state: &AppState,
    identity: &ClerkIdentity,
) -> Result<UserAccount, ApiError> {
    let auth = state.metadata.auth();
    match state
        .auth_cache
        .clerk_user(ClerkUserKey::identity(identity), || {
            auth.resolve_existing_clerk_user(identity)
        })
        .await?
    {
        Some(user) => Ok(user),
        None => reconcile_clerk_scope_user(state, identity).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderValue, header::AUTHORIZATION};

    #[test]
    fn caller_event_source_names_the_client_channel_from_the_bearer() {
        let with_bearer = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
            headers
        };
        assert_eq!(
            caller_event_source(&with_bearer(&format!(
                "Bearer {CLI_SESSION_TOKEN_PREFIX}session"
            ))),
            EventSource::Cli
        );
        assert_eq!(
            caller_event_source(&with_bearer("Bearer clerk.jwt.token")),
            EventSource::Web
        );
        assert_eq!(caller_event_source(&HeaderMap::new()), EventSource::Api);
        assert_eq!(
            caller_event_source(&with_bearer("Basic opaque")),
            EventSource::Api
        );
    }
}
