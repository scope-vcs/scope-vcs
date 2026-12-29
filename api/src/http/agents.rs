use crate::{
    auth::scope::{require_clerk_scope_user, require_reconciled_clerk_scope_user},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use axum::{Json, extract::State, http::HeaderMap};
use scope_api_contract::{ConnectedAgentResponse, ConnectedAgentsResponse, SetAgentAccessRequest};
use scope_postgres::db::AgentConnection;

pub(crate) async fn list_agents(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ConnectedAgentsResponse>, ApiError> {
    let user = require_clerk_scope_user(&state, &headers).await?;
    connected_agents(&state, &user.id).await
}

pub(crate) async fn set_agent_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<SetAgentAccessRequest>,
) -> Result<Json<ConnectedAgentsResponse>, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    let revoked_at_unix = if input.allowed {
        None
    } else {
        Some(unix_now()?)
    };
    state
        .metadata
        .auth()
        .set_agent_revocation(&user.id, &input.client_id, revoked_at_unix)
        .await?;
    state.auth_cache.forget_user(&user.id, &[]);
    connected_agents(&state, &user.id).await
}

async fn connected_agents(
    state: &AppState,
    user_id: &str,
) -> Result<Json<ConnectedAgentsResponse>, ApiError> {
    let agents = state
        .metadata
        .auth()
        .agent_connections(user_id)
        .await?
        .into_iter()
        .map(
            |AgentConnection {
                 client_id,
                 name,
                 last_used_at_unix,
                 revoked,
             }| ConnectedAgentResponse {
                client_id,
                name,
                last_used_at_unix,
                revoked,
            },
        )
        .collect();
    Ok(Json(ConnectedAgentsResponse { agents }))
}
