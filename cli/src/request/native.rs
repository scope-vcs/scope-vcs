use super::{
    RequestCommandOutcome,
    args::{RequestPushArgs, RequestStartArgs},
    outcome::{NativeRevisionResult, RequestCommandResult},
};
use crate::{
    api::{
        ApiSession, RequestTarget, StartRequestParams, attach_request_change, get_request,
        start_request,
    },
    display::short_oid,
    error::CliError,
    native_vcs::{NativeRemote, Workspace, push_request_revision, store_base},
};
use scope_api_contract::ViewId;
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
    RequestCommandOutcome::new(command, RequestCommandResult::NativeRevision(result), lines)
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

fn workspace_request_id(
    api: ApiSession<'_>,
    workspace: &Workspace,
    reference: &str,
) -> anyhow::Result<String> {
    let request = get_request(api, target(workspace, reference))?.request;
    require_workspace_view(workspace, &request.view)?;
    Ok(request.id)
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
        let id = workspace_request_id(api, &workspace, &reference)?;
        attach_request_change(api, target(&workspace, &id), name.clone())?
    } else {
        if let Some(view) = &args.view {
            require_workspace_view(&workspace, view)?;
        }
        start_request(
            api,
            StartRequestParams {
                base: None,
                owner: &workspace.marker.owner,
                repo: &workspace.marker.repo,
                name: name.clone(),
                title: args.title.clone(),
                view: workspace.marker.view.clone().into(),
                resolves: args.resolves,
            },
        )?
    };
    require_workspace_view(&workspace, &started.request.view)?;
    let request_id = started.request.id.clone();
    let remote = NativeRemote::new(api, &workspace.marker.owner, &workspace.marker.repo);
    let message = args.title.unwrap_or(name);
    let revision = push_request_revision(&remote, &mut workspace, &request_id, &message, true)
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
    let request_id = workspace_request_id(api, &workspace, reference)?;
    let remote = NativeRemote::new(api, &workspace.marker.owner, &workspace.marker.repo);
    let revision = push_request_revision(&remote, &mut workspace, &request_id, "", false)?;
    let result = NativeRevisionResult {
        repository: workspace.repository(),
        request_id,
        request: None,
        revision,
    };
    Ok(outcome("request.push", &workspace, result, Vec::new()))
}
