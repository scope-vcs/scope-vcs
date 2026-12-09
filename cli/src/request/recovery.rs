use super::local::RequestContext;
use crate::{api::RequestSummaryResponse, error::CliError};
use serde_json::json;

pub(super) fn request_partial(
    context: &RequestContext,
    request: &RequestSummaryResponse,
    branch: &str,
    failed_step: &str,
    push_succeeded: bool,
    cause: anyhow::Error,
) -> anyhow::Error {
    let retry = vec![
        "scope",
        "request",
        "push",
        "--remote",
        &context.target.remote,
        "--request",
        &request.id,
    ];
    let needs_checkout = matches!(failed_step, "save_local_metadata" | "configure_tracking");
    let binding_recovery = if needs_checkout {
        format!(
            " After the push succeeds, run `scope request checkout --remote {} --request {} --branch {branch}` to restore the local branch association.",
            context.target.remote, request.id
        )
    } else {
        String::new()
    };
    let message = format!(
        "request {} exists in {}/{} on local branch '{}'; {} failed: {cause}. {} Retry from this branch with `scope request push --remote {} --request {}`.{} Do not run request start again.",
        request.id,
        context.target.owner,
        context.target.repo,
        branch,
        failed_step,
        if push_succeeded {
            "The request head was pushed successfully."
        } else {
            "The request head has not been confirmed pushed."
        },
        context.target.remote,
        request.id,
        binding_recovery,
    );
    let mut receipt = json!({
        "repository": format!("{}/{}", context.target.owner, context.target.repo),
        "request_id": request.id,
        "request_handle": request.handle,
        "branch": branch,
        "failed_step": failed_step,
        "remote_push_confirmed": push_succeeded,
        "retry_command": retry,
    });
    if needs_checkout {
        receipt["follow_up_command"] = json!([
            "scope",
            "request",
            "checkout",
            "--remote",
            context.target.remote,
            "--request",
            request.id,
            "--branch",
            branch,
        ]);
    }
    CliError::partial(message, receipt).into()
}
