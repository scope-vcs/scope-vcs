use super::{
    RequestCommandOutcome,
    args::{RequestPushArgs, RequestStartArgs},
    change::request_change,
    outcome::NativeRevisionResult,
};
use crate::{
    api::{
        ApiSession, RequestSummaryResponse, RequestTarget, attach_request_change, get_request,
        start_request,
    },
    display::short_oid,
    error::CliError,
    native_vcs::{NativeRemote, Workspace, push_request_revision, store_base},
};
use scope_api_contract::{ErrorCode, ErrorResponse, ViewId};
use scope_vcs::NativeRequestRevisionResponse;
use std::path::Path;

fn unsupported(flag: &str) -> anyhow::Error {
    CliError::usage(format!(
        "{flag} is not supported in a native workspace yet; start or push the request without it"
    ))
    .into()
}

fn revision_line(revision: &NativeRequestRevisionResponse) -> String {
    format!(
        "Pushed revision {} ({} files, +{} -{})",
        short_oid(&revision.head_oid),
        revision.changed_files,
        revision.additions,
        revision.deletions
    )
}

fn outcome(
    command: &'static str,
    workspace: &Workspace,
    result: NativeRevisionResult,
    mut lines: Vec<String>,
) -> RequestCommandOutcome {
    lines.extend(result.revision.as_ref().map(revision_line));
    if result.revision.is_none() {
        lines.push(format!(
            "No local edits yet in {}; run scope request push after editing",
            workspace.root.display()
        ));
    }
    RequestCommandOutcome::new(command, result, lines)
}

fn require_workspace_view(workspace: &Workspace, view: &ViewId) -> anyhow::Result<()> {
    let view = view.as_str();
    if workspace.marker.view.as_str() != view {
        return Err(CliError::usage(format!(
            "this workspace uses view '{}'. Run this command in a workspace with the request's view '{view}'",
            workspace.marker.view
        )).into());
    }
    Ok(())
}

fn target<'a>(workspace: &'a Workspace, request_id: &'a str) -> RequestTarget<'a> {
    RequestTarget {
        owner: &workspace.marker.owner,
        repo: &workspace.marker.repo,
        request_id,
    }
}

fn workspace_request(
    api: ApiSession<'_>,
    workspace: &Workspace,
    reference: &str,
) -> anyhow::Result<RequestSummaryResponse> {
    let request = get_request(api, target(workspace, reference))?.request;
    require_workspace_view(workspace, &request.view)?;
    Ok(request)
}

fn seen_head(
    workspace: &Workspace,
    request: &RequestSummaryResponse,
    replace_head: Option<&str>,
) -> anyhow::Result<String> {
    let change = request_change(request)?;
    let (request_id, head) = (&request.id, change.head_oid.as_str());
    let remembered = workspace.marker.request_heads.get(request_id);
    let known = match replace_head {
        Some(replaced) => replaced == head,
        None => {
            change.pushed_at_unix.is_none() || remembered.is_some_and(|seen| seen.contains(head))
        }
    };
    if known {
        return Ok(head.to_string());
    }
    let message = match replace_head {
        Some(replaced) => format!(
            "--replace-head {replaced} is not the request's current revision {head}; nothing was replaced"
        ),
        None => format!(
            "request {request_id} has revision {head}, which this workspace has not recorded; nothing was replaced"
        ),
    };
    let repository = workspace.repository();
    Err(CliError::with_recovery(
        ErrorResponse::new(ErrorCode::Conflict, message),
        serde_json::json!({
            "request_id": request_id,
            "current_head_oid": head,
            "recovery": format!("The current revision may come from another copy or an older CLI. Review it with `scope --repo {repository} request diff --request {request_id}`, bring any missing edits into this workspace, then run `scope request push --request {request_id} --replace-head {head}`."),
        }),
    )
    .into())
}

pub(super) fn start(
    root: &Path,
    api: ApiSession<'_>,
    args: RequestStartArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.base.is_some() {
        return Err(unsupported("--base"));
    }
    let mut workspace = Workspace::discover(root, &store_base()?)?;
    workspace.marker.require_settled()?;
    let name = args.name.trim().to_string();
    scope_domain::requests::validate_chosen_request_name(&name)
        .map_err(|error| CliError::usage(error.message))?;
    let started = if let Some(reference) = args.for_request {
        let id = workspace_request(api, &workspace, &reference)?.id;
        attach_request_change(api, target(&workspace, &id), name.clone())?
    } else {
        let alternative = args.alternative(api, &workspace.marker.owner, &workspace.marker.repo)?;
        if alternative
            .as_ref()
            .is_some_and(|a| matches!(a.base, crate::api::RequestBase::Request { .. }))
        {
            return Err(CliError::usage(
                "start an alternative to a stacked request in a Git checkout",
            )
            .into());
        }
        if let Some(view) = alternative.as_ref().map(|a| &a.view).or(args.view.as_ref()) {
            require_workspace_view(&workspace, view)?;
        }
        start_request(
            api,
            &workspace.marker.owner,
            &workspace.marker.repo,
            &args.start_input(
                name.clone(),
                workspace.marker.view.clone().into(),
                None,
                alternative,
            ),
        )?
    };
    require_workspace_view(&workspace, &started.request.view)?;
    let request_id = started.request.id.clone();
    let head_oid = request_change(&started.request)?.head_oid.as_str();
    let remote = NativeRemote::new(api, &workspace.marker.owner, &workspace.marker.repo);
    let message = args.title.unwrap_or(name);
    let seen = (request_id.as_str(), head_oid);
    let revision = push_request_revision(&remote, &mut workspace, seen, &message, true)
        .map_err(|error| {
            CliError::with_recovery(
                crate::error::response(&error),
                serde_json::json!({
                    "request_id": request_id,
                    "recovery": format!("Request {request_id} exists. After fixing the error, run `scope request push --request {request_id}`."),
                    "retry_command": ["scope", "request", "push", "--request", request_id],
                }),
            )
        })?;
    let lines = vec![format!(
        "Started request {} ({request_id}) in {}",
        started.request.handle,
        workspace.repository()
    )];
    let result = NativeRevisionResult {
        repository: workspace.repository(),
        request_id,
        request: Some(started.request),
        revision,
    };
    Ok(outcome("request.start", &workspace, result, lines))
}

pub(super) fn push(
    root: &Path,
    api: ApiSession<'_>,
    args: RequestPushArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.base.is_some() {
        return Err(unsupported("--base"));
    }
    if args.base_revision.is_some() {
        return Err(unsupported("--base-revision"));
    }
    let mut workspace = Workspace::discover(root, &store_base()?)?;
    workspace.marker.require_settled()?;
    let reference = args
        .target
        .request
        .as_deref()
        .or(workspace.marker.request.as_deref())
        .ok_or_else(|| {
            CliError::usage(
                "this workspace has no request yet; run scope request start or pass --request",
            )
        })?;
    let request = workspace_request(api, &workspace, reference)?;
    let head_oid = seen_head(&workspace, &request, args.replace_head.as_deref())?;
    let request_id = request.id;
    let remote = NativeRemote::new(api, &workspace.marker.owner, &workspace.marker.repo);
    let seen = (request_id.as_str(), head_oid.as_str());
    let revision = push_request_revision(&remote, &mut workspace, seen, "", false)?;
    let result = NativeRevisionResult {
        repository: workspace.repository(),
        request_id,
        request: None,
        revision,
    };
    Ok(outcome("request.push", &workspace, result, Vec::new()))
}
