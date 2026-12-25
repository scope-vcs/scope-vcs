use super::*;
use crate::git_repo::{
    fetch_existing_refspecs_with_bearer, fetch_scope_ref_with_bearer, scope_branch_refspec,
};

pub(super) fn view_url(context: &local::RequestContext, view: &ViewId) -> String {
    context.target.url_for_view(&view.clone().into())
}

pub(super) fn request_refs(
    context: &local::RequestContext,
    view: &ViewId,
    name: &str,
) -> (String, String) {
    let source = format!("refs/requests/{name}");
    let remote = &context.target.remote;
    let tracking = format!("refs/scope/requests/{remote}/{}/{name}", view.as_str());
    (source, tracking)
}

pub(super) fn fetch_request(
    repo: &GitRepo,
    context: &local::RequestContext,
    view: &ViewId,
    name: &str,
    bearer: Bearer<'_>,
) -> anyhow::Result<Option<String>> {
    let (source, tracking) = request_refs(context, view, name);
    fetch_scope_ref_with_bearer(repo, &view_url(context, view), (&source, &tracking), bearer)
}

pub(super) fn require_request(
    repo: &GitRepo,
    context: &local::RequestContext,
    view: &ViewId,
    name: &str,
    bearer: Bearer<'_>,
) -> anyhow::Result<String> {
    fetch_request(repo, context, view, name, bearer)?.ok_or_else(|| {
        CliError::conflict(format!(
            "refs/requests/{name} is not on Scope yet; Git serves a request after its first pushed revision"
        ))
        .into()
    })
}

pub(super) fn fetch_main_with_request(
    repo: &GitRepo,
    context: &local::RequestContext,
    request: &RequestSummaryResponse,
    bearer: Bearer<'_>,
) -> anyhow::Result<Option<(String, String)>> {
    let change = change::request_change(request)?;
    if change.pushed_at_unix.is_none() || !matches!(change.base, RequestBase::Main { .. }) {
        return Ok(None);
    }
    let remote = &context.target.remote;
    let (source, tracking) = request_refs(context, &request.view, &change.branch_name);
    let refspecs = [
        scope_branch_refspec(remote, crate::push::DEFAULT_SCOPE_BRANCH),
        format!("+{source}:{tracking}"),
    ];
    let url = view_url(context, &request.view);
    let failure = local::REFRESH_FAILED;
    if !fetch_existing_refspecs_with_bearer(repo, &url, &refspecs, bearer, failure)? {
        return Ok(None);
    }
    let tip = git_line(repo, &["rev-parse", "--verify", &tracking])?;
    Ok(Some((local::fetched_main(repo, remote)?, tip)))
}
