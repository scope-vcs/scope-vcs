use crate::{
    auth::{cache::ClerkUserKey, clerk::bearer_token, tokens::token_hash},
    clerk_backend::{ClerkOAuthAccessToken, ClerkOAuthTokenCheck},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use axum::http::HeaderMap;
use scope_domain::account::{
    UserAccount,
    agent_access::{AgentGrant, AgentScope},
};
use std::time::Duration;

pub(crate) struct AgentCaller {
    pub(crate) user: UserAccount,
    grant: AgentGrant,
}

impl AgentCaller {
    pub(crate) fn allows(&self, scope: AgentScope) -> bool {
        self.grant.allows(scope)
    }
}

pub(crate) async fn require_agent_caller(
    state: &AppState,
    headers: &HeaderMap,
    resource: &str,
) -> Result<AgentCaller, ApiError> {
    let token =
        bearer_token(headers)?.ok_or_else(|| ApiError::unauthorized("agent sign-in required"))?;
    let token = verified_agent_token(state, token, unix_now()?).await?;
    if !token.audiences.iter().any(|audience| audience == resource) {
        return Err(ApiError::unauthorized(
            "agent token was issued for another resource",
        ));
    }
    let auth = state.metadata.auth();
    let user = state
        .auth_cache
        .clerk_user(ClerkUserKey::Subject(token.subject.clone()), || {
            auth.clerk_subject_user(&token.subject)
        })
        .await?
        .ok_or_else(|| {
            ApiError::unauthorized("sign in to Scope in a browser before connecting an agent")
        })?;
    Ok(AgentCaller {
        user,
        grant: AgentGrant::from_keys(token.scopes.iter().map(String::as_str)),
    })
}

pub(crate) async fn verified_agent_token(
    state: &AppState,
    token: &str,
    now_unix: u64,
) -> Result<ClerkOAuthAccessToken, ApiError> {
    state
        .auth_cache
        .agent_tokens
        .get_or_try_load(
            token_hash(token),
            |cached| unexpired_for(cached, now_unix).is_some(),
            move || async move {
                match state.clerk_backend.verify_oauth_access_token(token).await {
                    ClerkOAuthTokenCheck::Active(token) => {
                        let ttl = unexpired_for(&token, now_unix).unwrap_or_default();
                        Ok((token, ttl))
                    }
                    ClerkOAuthTokenCheck::Inactive => Err(ApiError::unauthorized(
                        "agent token is invalid, expired, or revoked",
                    )),
                    ClerkOAuthTokenCheck::Unavailable(diagnostic) => {
                        Err(ApiError::infrastructure_unavailable(format!(
                            "verify agent token: {diagnostic}"
                        )))
                    }
                }
            },
        )
        .await
}

fn unexpired_for(token: &ClerkOAuthAccessToken, now_unix: u64) -> Option<Duration> {
    token
        .expires_at_unix
        .filter(|expires_at_unix| now_unix < *expires_at_unix)
        .map(|expires_at_unix| Duration::from_secs(expires_at_unix - now_unix))
}
