use crate::after_commit::AfterCommit;
use crate::config::public_app_origin;
use crate::{
    auth::{
        clerk::bearer_token,
        cli::DeviceLoginPoll,
        scope::{require_clerk_scope_user, require_reconciled_clerk_scope_user},
    },
    config::CLI_SESSION_TOKEN_PREFIX,
    error::ApiError,
    http::responses::{
        BrowserLoginCompleteResponse, CliExchangeGrantResponse, CliSessionResponse,
        CliSessionsResponse, DeviceLoginCompleteResponse, user_response,
    },
    operation_analytics::{ObservedId, ObservedOperation},
    persistence::unix_now,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use scope_api_contract::{
    BrowserLoginExchangeRequest, BrowserLoginStartRequest, BrowserLoginStartResponse,
    CliExchangeGrantExchangeRequest, CliSessionRotationRequest, CliSessionStatusResponse,
    CliSessionTokenResponse, DeviceLoginPollResponse, DeviceLoginStartResponse, DeviceLoginStatus,
};
use scope_domain::account::{UserAccount, cli_auth::CliSessionSecret};
use scope_postgres::db::CliSessionSummary;
use scope_product_analytics::{CliSessionMethod, EventSource, ProductEvent, ProductOperation};

pub(crate) async fn start_cli_browser_login(
    State(state): State<AppState>,
    Json(request): Json<BrowserLoginStartRequest>,
) -> Result<Json<BrowserLoginStartResponse>, ApiError> {
    let app_origin = public_app_origin("build CLI browser login URL")?;
    let login = state
        .cli_auth()
        .start_browser_login(&app_origin, &request.callback_url, unix_now()?)
        .await?;
    Ok(Json(login))
}

pub(crate) async fn complete_cli_browser_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Json<BrowserLoginCompleteResponse>, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    let cli_auth = state.cli_auth();
    let completion = cli_auth.complete_browser_login(&request_id, &user, unix_now()?);
    let callback_url = observed_login(&state, &user, completion).await?;
    Ok(Json(BrowserLoginCompleteResponse { callback_url }))
}

pub(crate) async fn exchange_cli_browser_login(
    State(state): State<AppState>,
    Path(request_id): Path<String>,
    Json(request): Json<BrowserLoginExchangeRequest>,
) -> Result<Json<CliSessionTokenResponse>, ApiError> {
    let token = state
        .cli_auth()
        .exchange_browser_login(
            &request_id,
            &request.request_secret,
            &request.callback_code,
            unix_now()?,
        )
        .await?;
    state.after_commit([AfterCommit::Analytics(ProductEvent::cli_session_created(
        &token.identity.user_id,
        CliSessionMethod::Browser,
    ))]);
    Ok(Json(token))
}

pub(crate) async fn create_cli_exchange_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CliExchangeGrantResponse>, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    let grant = state
        .cli_auth()
        .create_exchange_grant(&user, unix_now()?)
        .await?;
    Ok(Json(grant))
}

pub(crate) async fn exchange_cli_grant(
    State(state): State<AppState>,
    Json(request): Json<CliExchangeGrantExchangeRequest>,
) -> Result<Json<CliSessionTokenResponse>, ApiError> {
    let token = state
        .cli_auth()
        .exchange_grant(&request.exchange_token, unix_now()?)
        .await?;
    state.after_commit([AfterCommit::Analytics(ProductEvent::cli_session_created(
        &token.identity.user_id,
        CliSessionMethod::ExchangeGrant,
    ))]);
    Ok(Json(token))
}

pub(crate) async fn list_cli_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CliSessionsResponse>, ApiError> {
    let user = require_clerk_scope_user(&state, &headers).await?;
    let sessions = state
        .metadata
        .auth()
        .list_cli_sessions_for_user(&user, unix_now()?)
        .await?
        .into_iter()
        .map(cli_session_response)
        .collect();
    Ok(Json(CliSessionsResponse { sessions }))
}

pub(crate) async fn revoke_cli_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    state
        .cli_auth()
        .revoke_session_for_user(&user, &session_id, unix_now()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn cli_session_response(session: CliSessionSummary) -> CliSessionResponse {
    CliSessionResponse {
        id: session.id,
        label: session.label,
        created_at_unix: session.created_at_unix,
        last_used_at_unix: session.last_used_at_unix,
        expires_at_unix: session.expires_at_unix,
    }
}

async fn observed_login<T>(
    state: &AppState,
    user: &UserAccount,
    completion: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    ObservedOperation {
        actor_user_id: &user.id,
        operation: ProductOperation::Login,
        source: EventSource::Cli,
        repository_id: ObservedId::default(),
        request_id: ObservedId::default(),
    }
    .run(state, completion)
    .await
}

pub(crate) async fn start_cli_device_login(
    State(state): State<AppState>,
) -> Result<Json<DeviceLoginStartResponse>, ApiError> {
    let app_origin = public_app_origin("build CLI login URL")?;
    let login = state
        .cli_auth()
        .start_device_login(&app_origin, unix_now()?)
        .await?;
    Ok(Json(login))
}

pub(crate) async fn complete_cli_device_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_code): Path<String>,
) -> Result<Json<DeviceLoginCompleteResponse>, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    let cli_auth = state.cli_auth();
    let completion = cli_auth.complete_device_login(&user_code, &user, unix_now()?);
    observed_login(&state, &user, completion).await?;
    Ok(Json(DeviceLoginCompleteResponse {
        status: DeviceLoginStatus::Complete,
    }))
}

pub(crate) async fn poll_cli_device_login(
    State(state): State<AppState>,
    Path(device_code): Path<String>,
) -> Result<Json<DeviceLoginPollResponse>, ApiError> {
    match state
        .cli_auth()
        .poll_device_login(&device_code, unix_now()?)
        .await?
    {
        DeviceLoginPoll::Pending { expires_at_unix } => Ok(Json(DeviceLoginPollResponse {
            status: DeviceLoginStatus::Pending,
            session_token: None,
            expires_at_unix,
            identity: None,
        })),
        DeviceLoginPoll::Complete {
            session_token,
            expires_at_unix,
            identity,
        } => {
            state.after_commit([AfterCommit::Analytics(ProductEvent::cli_session_created(
                &identity.user_id,
                CliSessionMethod::Device,
            ))]);
            Ok(Json(DeviceLoginPollResponse {
                status: DeviceLoginStatus::Complete,
                session_token: Some(session_token),
                expires_at_unix,
                identity: Some(identity.into()),
            }))
        }
    }
}

pub(crate) async fn get_current_cli_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CliSessionStatusResponse>, ApiError> {
    let session = state
        .cli_auth()
        .session_status(cli_session_bearer(&headers)?, unix_now()?)
        .await?;
    Ok(Json(CliSessionStatusResponse {
        user: user_response(session.user),
        token_rotation_due: session.token_rotation_due,
    }))
}

pub(crate) async fn rotate_current_cli_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CliSessionRotationRequest>,
) -> Result<StatusCode, ApiError> {
    let presented = cli_session_bearer(&headers)?;
    let proposed = CliSessionSecret::parse(&request.session_token)?;
    state
        .cli_auth()
        .rotate_session_token(presented, &proposed, unix_now()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn revoke_current_cli_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state
        .cli_auth()
        .revoke_session_token(cli_session_bearer(&headers)?, unix_now()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn cli_session_bearer(headers: &HeaderMap) -> Result<&str, ApiError> {
    let token = bearer_token(headers)?.ok_or_else(|| ApiError::unauthorized("sign in required"))?;
    if !token.starts_with(CLI_SESSION_TOKEN_PREFIX) {
        return Err(ApiError::unauthorized("CLI session required"));
    }
    Ok(token)
}
