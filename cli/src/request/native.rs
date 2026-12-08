use super::{
    RequestCommandOutcome,
    args::{RequestPushArgs, RequestStartArgs},
    outcome::{NativeRevisionResult, RequestCommandResult},
};
use crate::{
    api::{ApiSession, RequestTarget, StartRequestParams, get_request, start_request},
    display::short_oid,
    error::CliError,
    native_vcs::{NativeRemote, Workspace, has_local_edits, push_request_revision, store_base},
};
use anyhow::Context;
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

pub(super) fn start(
    root: &Path,
    api: ApiSession<'_>,
    args: RequestStartArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.base.is_some() {
        return Err(unsupported("--base"));
    }
    if args.for_request.is_some() {
        return Err(unsupported("--for"));
    }
    let mut workspace = Workspace::discover(root, &store_base()?)?;
    let name = args.name.trim().to_string();
    scope_domain::requests::validate_chosen_request_name(&name)
        .map_err(|error| CliError::usage(error.message))?;
    let view = match args.view {
        Some(view) => view,
        None => ViewId::parse(workspace.marker.view.as_str())
            .map_err(|error| CliError::usage(error.message))?,
    };
    let (owner, repo) = (
        workspace.marker.owner.clone(),
        workspace.marker.repo.clone(),
    );
    let started = start_request(
        api,
        StartRequestParams {
            base: None,
            owner: &owner,
            repo: &repo,
            name: name.clone(),
            title: args.title.clone(),
            view,
            resolves: args.resolves,
        },
    )?;
    let request_id = started.request.id.clone();
    let revision = if has_local_edits(&workspace)? {
        let remote = NativeRemote::new(api, &owner, &repo);
        let message = args.title.unwrap_or(name);
        Some(
            push_request_revision(&remote, &mut workspace, &request_id, &message).with_context(
                || {
                    format!(
                        "request {request_id} was started, but its first revision did not upload; run scope request push --request {request_id}"
                    )
                },
            )?,
        )
    } else {
        workspace.marker.request = Some(request_id.clone());
        workspace.marker.save(&workspace.root, &workspace.store)?;
        None
    };
    let lines = vec![format!(
        "Started request {} ({request_id}) in {owner}/{repo}",
        started.request.handle
    )];
    let result = NativeRevisionResult {
        repository: format!("{owner}/{repo}"),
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
    let (owner, repo) = (
        workspace.marker.owner.clone(),
        workspace.marker.repo.clone(),
    );
    let reference = args
        .target
        .request
        .or_else(|| workspace.marker.request.clone())
        .ok_or_else(|| {
            CliError::usage(
                "this workspace has no request yet; run scope request start or pass --request",
            )
        })?;
    let request_id = if reference.starts_with("req_") {
        reference
    } else {
        get_request(
            api,
            RequestTarget {
                owner: &owner,
                repo: &repo,
                request_id: &reference,
            },
        )?
        .request
        .id
    };
    let remote = NativeRemote::new(api, &owner, &repo);
    let revision = push_request_revision(&remote, &mut workspace, &request_id, "")?;
    let result = NativeRevisionResult {
        repository: format!("{owner}/{repo}"),
        request_id,
        request: None,
        revision: Some(revision),
    };
    Ok(outcome("request.push", &workspace, result, Vec::new()))
}
