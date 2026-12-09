use crate::{auth::clerk::bearer_token, config::CLI_SESSION_TOKEN_PREFIX};
use axum::{
    Json,
    extract::Request,
    middleware::Next,
    response::{IntoResponse, Response},
};
use scope_api_contract::{CLI_PROTOCOL_HEADER, CLI_PROTOCOL_VERSION, ErrorResponse};

pub(crate) async fn enforce(request: Request, next: Next) -> Response {
    if let Some(installed_protocol) = incompatible_cli_protocol(&request) {
        return (
            axum::http::StatusCode::UPGRADE_REQUIRED,
            Json(ErrorResponse::cli_upgrade_required(installed_protocol)),
        )
            .into_response();
    }

    next.run(request).await
}

fn incompatible_cli_protocol(request: &Request) -> Option<Option<u32>> {
    let path = request.uri().path();
    if !path.starts_with("/v1/") || path.starts_with("/v1/cli/") {
        return None;
    }
    let is_cli_session = bearer_token(request.headers())
        .ok()
        .flatten()
        .is_some_and(|token| token.starts_with(CLI_SESSION_TOKEN_PREFIX));
    if !is_cli_session {
        return None;
    }

    let installed = request
        .headers()
        .get(CLI_PROTOCOL_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok());
    (installed != Some(CLI_PROTOCOL_VERSION)).then_some(installed)
}
