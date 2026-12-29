use crate::{
    auth::{
        cache::{CachedAgentToken, ClerkUserKey},
        clerk::bearer_token,
        token_hash,
    },
    clerk_backend::{ClerkOAuthAccessToken, ClerkOAuthTokenCheck},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use axum::http::{HeaderMap, StatusCode};
use scope_domain::account::{
    UserAccount,
    agent_access::{AgentGrant, AgentScope, agent_display_name},
};
use std::time::Duration;
use tokio::time::Instant;

const REVOKED_AGENT_MESSAGE: &str =
    "you revoked this agent; allow it again under Connected agents in your Scope account settings";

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
    fresh: bool,
) -> Result<AgentCaller, ApiError> {
    let token =
        bearer_token(headers)?.ok_or_else(|| ApiError::unauthorized("agent sign-in required"))?;
    let token = verified_agent_token(state, token, unix_now()?, fresh).await?;
    if !token.audiences.iter().any(|audience| audience == resource) {
        return Err(ApiError::unauthorized(
            "agent token was issued for another resource",
        ));
    }
    let key = ClerkUserKey::Agent {
        subject: token.subject.clone(),
        client_id: token.client_id.clone(),
    };
    let user = state
        .auth_cache
        .clerk_user(key, || connected_agent_user(state, &token))
        .await?
        .ok_or_else(|| {
            ApiError::unauthorized("sign in to Scope in a browser before connecting an agent")
        })?;
    Ok(AgentCaller {
        user,
        grant: AgentGrant::from_keys(token.scopes.iter().map(String::as_str)),
    })
}

async fn connected_agent_user(
    state: &AppState,
    token: &ClerkOAuthAccessToken,
) -> Result<Option<UserAccount>, ApiError> {
    let now_unix = unix_now()?;
    let Some(agent) = state
        .metadata
        .auth()
        .agent_user(&token.subject, &token.client_id, now_unix)
        .await?
    else {
        return Ok(None);
    };
    if agent.revoked {
        return Err(ApiError::forbidden(REVOKED_AGENT_MESSAGE));
    }
    if agent.use_unrecorded {
        let (state, user_id, client_id) = (
            state.clone(),
            agent.user.id.clone(),
            token.client_id.clone(),
        );
        tokio::spawn(async move {
            if let Err(error) = record_agent_use(&state, &user_id, &client_id, now_unix).await {
                let error = error.operator_diagnostic();
                tracing::warn!(error, "could not record a connected agent");
            }
        });
    }
    Ok(Some(agent.user))
}

async fn record_agent_use(
    state: &AppState,
    user_id: &str,
    client_id: &str,
    now_unix: u64,
) -> Result<(), ApiError> {
    let auth = state.metadata.auth();
    if !auth.record_agent_use(user_id, client_id, now_unix).await? {
        return Ok(());
    }
    let name = state
        .clerk_backend
        .oauth_application_name(client_id)
        .await
        .map_err(|diagnostic| {
            ApiError::infrastructure_unavailable(format!("name a connected agent: {diagnostic}"))
        })?;
    if let Some(name) = name.as_deref().and_then(agent_display_name) {
        auth.name_agent(user_id, client_id, &name).await?;
    }
    Ok(())
}

pub(crate) async fn verified_agent_token(
    state: &AppState,
    token: &str,
    now_unix: u64,
    fresh: bool,
) -> Result<ClerkOAuthAccessToken, ApiError> {
    let cached =
        checked_agent_token(state, token, now_unix, |cached| !fresh || cached.is_fresh()).await?;
    if let Some(slot) = state.auth_cache.begin_agent_token_recheck(&cached) {
        let (state, token) = (state.clone(), token.to_string());
        tokio::spawn(async move {
            let _slot = slot;
            if let Err(error) =
                checked_agent_token(&state, &token, now_unix, CachedAgentToken::is_fresh).await
                && error.status() != StatusCode::UNAUTHORIZED
            {
                let error = error.operator_diagnostic();
                tracing::warn!(error, "could not check a remembered agent token again");
            }
        });
    }
    Ok(cached.token)
}

async fn checked_agent_token(
    state: &AppState,
    token: &str,
    now_unix: u64,
    usable: impl FnOnce(&CachedAgentToken) -> bool,
) -> Result<CachedAgentToken, ApiError> {
    let hash = &token_hash(token);
    let agent_tokens = &state.auth_cache.agent_tokens;
    agent_tokens
        .get_or_try_load(
            hash.clone(),
            |cached| unexpired_for(&cached.token, now_unix).is_some() && usable(cached),
            move || async move {
                let checked_at = Instant::now();
                match state.clerk_backend.verify_oauth_access_token(token).await {
                    ClerkOAuthTokenCheck::Active(token) => {
                        let ttl = unexpired_for(&token, now_unix).unwrap_or_default();
                        Ok((CachedAgentToken::checked_at(token, checked_at), ttl))
                    }
                    ClerkOAuthTokenCheck::Inactive => {
                        agent_tokens.remove_known(hash);
                        Err(ApiError::unauthorized(
                            "agent token is invalid, expired, or revoked",
                        ))
                    }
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
