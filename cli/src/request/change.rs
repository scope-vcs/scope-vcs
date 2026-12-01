use crate::api::{RequestChangeResponse, RequestSummaryResponse};
use crate::error::CliError;
use scope_api_contract::{ErrorCode, ErrorResponse};

pub(super) fn request_change(
    request: &RequestSummaryResponse,
) -> anyhow::Result<&RequestChangeResponse> {
    request
        .change
        .as_ref()
        .ok_or_else(|| no_change_yet(request).into())
}

pub(super) fn start_for_command(request: &RequestSummaryResponse) -> String {
    let branch = request
        .ask
        .as_ref()
        .map_or("<branch>", |ask| ask.suggested_branch_name.as_str());
    let flag = if request.permissions.can_attach_change {
        "--for"
    } else {
        "--resolves"
    };
    format!("scope request start {branch} {flag} {}", request.handle)
}

fn no_change_yet(request: &RequestSummaryResponse) -> CliError {
    let command = start_for_command(request);
    CliError::new(
        ErrorResponse::new(
            ErrorCode::Conflict,
            format!("request {} is an ask with no change yet", request.handle),
        )
        .with_instruction(format!("Start one with `{command}`.")),
    )
}
