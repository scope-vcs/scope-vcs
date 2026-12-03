use crate::after_commit::AfterCommit;
use crate::{
    auth::{
        clerk::bearer_token,
        cli::{CliAuthService, DeviceLoginPoll},
        scope::require_reconciled_clerk_scope_user,
    },
    config::CLI_SESSION_TOKEN_PREFIX,
    error::ApiError,
    http::{
        origins::public_app_origin,
        responses::{DeviceLoginCompleteResponse, user_response},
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
    CliSessionRotationRequest, CliSessionStatusResponse, DeviceLoginPollResponse,
    DeviceLoginStartResponse, DeviceLoginStatus,
};
use scope_domain::account::cli_auth::CliSessionSecret;
use scope_product_analytics::{CliSessionMethod, EventSource, ProductEvent, ProductOperation};

pub(crate) async fn start_cli_device_login(
    State(state): State<AppState>,
) -> Result<Json<DeviceLoginStartResponse>, ApiError> {
    let app_origin = public_app_origin("build CLI login URL")?;
    let login = CliAuthService::new(state.metadata.auth())
        .start_device_login(&app_origin, unix_now()?)
        .await?;

    Ok(Json(DeviceLoginStartResponse {
        device_code: login.device_code,
        user_code: login.user_code,
        verification_url: login.verification_url,
        expires_at_unix: login.expires_at_unix,
        poll_interval_secs: login.poll_interval_secs,
    }))
}

pub(crate) async fn complete_cli_device_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_code): Path<String>,
) -> Result<Json<DeviceLoginCompleteResponse>, ApiError> {
    let user = require_reconciled_clerk_scope_user(&state, &headers).await?;
    ObservedOperation {
        actor_user_id: &user.id,
        operation: ProductOperation::Login,
        source: EventSource::Cli,
        repository_id: ObservedId::default(),
        request_id: ObservedId::default(),
    }
    .run(
        &state,
        CliAuthService::new(state.metadata.auth()).complete_device_login(
            &user_code,
            &user,
            unix_now()?,
        ),
    )
    .await?;

    Ok(Json(DeviceLoginCompleteResponse {
        status: DeviceLoginStatus::Complete,
    }))
}

pub(crate) async fn poll_cli_device_login(
    State(state): State<AppState>,
    Path(device_code): Path<String>,
) -> Result<Json<DeviceLoginPollResponse>, ApiError> {
    match CliAuthService::new(state.metadata.auth())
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
    let session = CliAuthService::new(state.metadata.auth())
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
    CliAuthService::new(state.metadata.auth())
        .rotate_session_token(presented, &proposed, unix_now()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn revoke_current_cli_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    CliAuthService::new(state.metadata.auth())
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
