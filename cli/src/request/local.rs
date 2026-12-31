use crate::api::ApiSession;
use crate::display::short_oid;
use crate::{
    api::{
        RepoSummaryResponse, RequestSummaryResponse, RequestTarget, get_repo, get_request,
        request_named,
    },
    error::CliError,
    git_repo::{
        GitRepo, GitSnapshot, StaleRefLease, branch_config_value, current_branch,
        fetch_scope_remote_with_bearer, git_line, git_output_in_repo, is_ancestor,
        scope_remote_head_oid, set_branch_config_value,
    },
    git_transport::ScopeRemote,
    push::DEFAULT_SCOPE_BRANCH,
    repository_views::repository_views,
};
use anyhow::{Context, bail};
use scope_api_contract::{RequestBase, ViewId};
use scope_domain::{requests::RequestReference, views::Views};

pub(crate) const REQUEST_REMOTE_KEY: &str = "scopeRequestRemote";
pub(crate) const REQUEST_ID_KEY: &str = "scopeRequestId";
const REQUEST_NAME_KEY: &str = "scopeRequestName";
const REQUEST_OWNER_KEY: &str = "scopeRequestOwner";
const REQUEST_REPO_KEY: &str = "scopeRequestRepo";
const REQUEST_VIEW_KEY: &str = "scopeRequestView";
const MAX_COMMITS_BEHIND_MAIN: usize = 100;

pub(crate) struct RequestContext {
    pub(super) checkout: Option<GitSnapshot>,
    pub(super) target: ScopeRemote,
    pub(super) repo: RepoSummaryResponse,
    pub(super) views: Views,
}

impl RequestContext {
    pub(crate) fn new(
        checkout: Option<GitSnapshot>,
        target: ScopeRemote,
        repo: RepoSummaryResponse,
    ) -> anyhow::Result<Self> {
        let views = repository_views(&repo)?;
        Ok(Self {
            checkout,
            target,
            repo,
            views,
        })
    }
}

pub(super) fn load_context(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    remote: Option<&str>,
) -> anyhow::Result<RequestContext> {
    let checkout = git_repo.map(GitSnapshot::read).transpose()?;
    let target = crate::context::resolve_repository(checkout.as_ref(), api.base_url, remote)?;
    let repo = get_repo(api, &target.owner, &target.repo)?;
    RequestContext::new(checkout, target, repo)
}

pub(super) fn load_context_and_request_id(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    remote: Option<String>,
    request_id: Option<String>,
) -> anyhow::Result<(RequestContext, String)> {
    let context = load_context(git_repo, api, remote.as_deref())?;
    let request_id = request_id_for_context(api, &context, request_id)?;
    Ok((context, request_id))
}

pub(super) const REFRESH_FAILED: &str =
    "refresh Scope Git remote failed; the request was not changed";

pub(super) fn refresh_main_projection(
    git_repo: &GitRepo,
    target: &ScopeRemote,
    view: &ViewId,
    bearer: crate::api::Bearer<'_>,
) -> anyhow::Result<String> {
    fetch_main_projection(
        git_repo,
        &target.remote,
        &target.url_for_view(&view.clone().into()),
        bearer,
    )
}

fn fetch_main_projection(
    git_repo: &GitRepo,
    remote: &str,
    fetch_url: &str,
    bearer: crate::api::Bearer<'_>,
) -> anyhow::Result<String> {
    fetch_scope_remote_with_bearer(
        git_repo,
        fetch_url,
        remote,
        DEFAULT_SCOPE_BRANCH,
        bearer,
        None,
        REFRESH_FAILED,
    )?;
    fetched_main(git_repo, remote)
}

pub(super) fn fetched_main(git_repo: &GitRepo, remote: &str) -> anyhow::Result<String> {
    scope_remote_head_oid(git_repo, remote, DEFAULT_SCOPE_BRANCH)?
        .context("Scope main projection did not produce a local remote ref")
}

pub(super) fn request_moved_on_server() -> CliError {
    CliError::conflict("Someone else updated this request. Fetch it and try again.")
}

pub(super) fn request_push_error(error: anyhow::Error, request_id: &str) -> anyhow::Error {
    if error.is::<StaleRefLease>() {
        request_moved_on_server().into()
    } else {
        error.context(format!("push request branch for {request_id}"))
    }
}

pub(super) fn attached_request_id(
    branch: &str,
    context: &RequestContext,
) -> anyhow::Result<String> {
    let attachment = context
        .checkout
        .as_ref()
        .and_then(|checkout| request_attachment(checkout, branch))
        .ok_or_else(|| CliError::usage("restack requires a branch attached to a Scope request; use scope request checkout first"))?;
    validate_stored_request_target(&attachment, context)?;
    if attachment.remote != Some(context.target.remote.as_str()) {
        return Err(
            CliError::usage("the branch is attached through a different Scope remote").into(),
        );
    }
    Ok(attachment.id.to_string())
}

pub(super) fn request_id_for_context(
    api: ApiSession<'_>,
    context: &RequestContext,
    request_id: Option<String>,
) -> anyhow::Result<String> {
    maybe_request_id_for_context(api, context, request_id)?.ok_or_else(|| {
        crate::error::CliError::usage(
            "select a visible request with --request <handle-or-id>, or check out its branch",
        )
        .into()
    })
}

pub(super) fn maybe_request_id_for_context(
    api: ApiSession<'_>,
    context: &RequestContext,
    request_id: Option<String>,
) -> anyhow::Result<Option<String>> {
    if let Some(reference) = normalized_optional_arg(request_id) {
        return explicit_request_id(api, &context.target.owner, &context.target.repo, &reference);
    }
    let request_name = if let Some(checkout) = &context.checkout {
        let Some(branch) = checkout.branch() else {
            return Ok(None);
        };
        if let Some(attachment) = request_attachment(checkout, branch) {
            validate_stored_request_target(&attachment, context)?;
            return Ok(Some(attachment.id.to_string()));
        }
        inferred_request_name(
            branch,
            &context.target.remote,
            checkout.branch_config_value(branch, "remote"),
            checkout.branch_config_value(branch, "merge"),
        )
    } else {
        return Ok(crate::native_vcs::workspace_marker(
            &std::env::current_dir().context("inspect current directory")?,
        )
        .filter(|marker| {
            (marker.owner.as_str(), marker.repo.as_str())
                == (context.target.owner.as_str(), context.target.repo.as_str())
        })
        .and_then(|marker| marker.request));
    };
    Ok(request_named(
        api,
        &context.target.owner,
        &context.target.repo,
        &request_name,
    )?
    .map(|request| request.id))
}

pub(super) fn explicit_request_id(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    reference: &str,
) -> anyhow::Result<Option<String>> {
    if reference.starts_with("req_") {
        return Ok(Some(reference.to_string()));
    }
    if !matches!(RequestReference::parse(reference), RequestReference::Id(_)) {
        let target = RequestTarget {
            owner,
            repo,
            request_id: reference,
        };
        match get_request(api, target) {
            Ok(detail) => return Ok(Some(detail.request.id)),
            Err(error)
                if error.downcast_ref::<CliError>().is_some_and(|cli| {
                    cli.response().code == scope_api_contract::ErrorCode::NotFound
                }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(request_named(api, owner, repo, reference)?.map(|request| request.id))
}

fn inferred_request_name(
    branch: &str,
    selected_remote: &str,
    tracking_remote: Option<&str>,
    merge_ref: Option<&str>,
) -> String {
    if tracking_remote == Some(selected_remote)
        && let Some(request_name) =
            merge_ref.and_then(|request_ref| request_ref.strip_prefix("refs/heads/"))
    {
        return request_name.to_string();
    }
    branch.to_string()
}

struct RequestAttachment<'a> {
    id: &'a str,
    owner: Option<&'a str>,
    repo: Option<&'a str>,
    remote: Option<&'a str>,
    name: Option<&'a str>,
}

fn request_attachment<'a>(
    checkout: &'a GitSnapshot,
    branch: &str,
) -> Option<RequestAttachment<'a>> {
    let value = |key| checkout.branch_config_value(branch, key);
    Some(RequestAttachment {
        id: value(REQUEST_ID_KEY)?,
        owner: value(REQUEST_OWNER_KEY),
        repo: value(REQUEST_REPO_KEY),
        remote: value(REQUEST_REMOTE_KEY),
        name: value(REQUEST_NAME_KEY),
    })
}

pub(crate) enum RequestComparison {
    Main,
    Request(String),
    Unavailable(String),
}

pub(crate) fn resolve_request_comparison_ref(
    checkout: &GitSnapshot,
    branch: &str,
    target: &ScopeRemote,
    resolved_request: Option<&RequestSummaryResponse>,
) -> RequestComparison {
    let Some(attachment) = request_attachment(checkout, branch) else {
        return RequestComparison::Main;
    };
    if attachment.owner != Some(target.owner.as_str())
        || attachment.repo != Some(target.repo.as_str())
        || attachment.remote != Some(target.remote.as_str())
    {
        return RequestComparison::Main;
    }
    let name = resolved_request
        .filter(|request| request.id == attachment.id)
        .and_then(|request| request.change.as_ref())
        .map(|change| change.branch_name.as_str())
        .or(attachment.name);
    match name {
        Some(name) => RequestComparison::Request(request_remote_ref(&target.remote, name)),
        None => RequestComparison::Unavailable(attachment.id.to_string()),
    }
}

fn validate_stored_request_target(
    attachment: &RequestAttachment,
    context: &RequestContext,
) -> anyhow::Result<()> {
    match (attachment.owner, attachment.repo) {
        (Some(owner), Some(repo))
            if owner == context.target.owner && repo == context.target.repo =>
        {
            Ok(())
        }
        (Some(owner), Some(repo)) => bail!(
            "current branch belongs to Scope repository {owner}/{repo}, but remote {} targets {}/{}; pass the correct --remote",
            context.target.remote,
            context.target.owner,
            context.target.repo
        ),
        _ => bail!(
            "current branch request metadata is incomplete; pass --request <handle-or-id> explicitly"
        ),
    }
}

pub(super) fn store_request_metadata(
    git_repo: &GitRepo,
    branch: &str,
    context: &RequestContext,
    request: &RequestSummaryResponse,
) -> anyhow::Result<()> {
    let change = super::change::request_change(request)?;
    set_branch_config_value(git_repo, branch, REQUEST_OWNER_KEY, &context.target.owner)?;
    set_branch_config_value(git_repo, branch, REQUEST_REPO_KEY, &context.target.repo)?;
    set_branch_config_value(git_repo, branch, REQUEST_REMOTE_KEY, &context.target.remote)?;
    set_branch_config_value(git_repo, branch, REQUEST_ID_KEY, &request.id)?;
    set_branch_config_value(git_repo, branch, REQUEST_NAME_KEY, &change.branch_name)?;
    set_branch_config_value(git_repo, branch, REQUEST_VIEW_KEY, request.view.as_str())?;

    if branch != DEFAULT_SCOPE_BRANCH
        && matches!(change.base, RequestBase::Main { .. })
        && let Some(checkout) = &context.checkout
        && ["t3-merge-base-ref", "t3-merge-base", "gh-merge-base"]
            .iter()
            .filter_map(|key| checkout.branch_config_value(branch, key))
            .all(|base| {
                matches!(
                    base,
                    "main" | "refs/heads/main" | "origin/main" | "refs/remotes/origin/main"
                )
            })
    {
        set_branch_config_value(
            git_repo,
            branch,
            "t3-merge-base-ref",
            &request_remote_ref(&context.target.remote, DEFAULT_SCOPE_BRANCH),
        )?;
    }
    Ok(())
}

pub(super) fn adoptable_current_branch(
    git_repo: &GitRepo,
    base_oid: &str,
    rebase_onto: &str,
    may_trail_base: bool,
) -> anyhow::Result<(String, String)> {
    let branch = current_branch(git_repo)?;
    if branch == DEFAULT_SCOPE_BRANCH {
        return Err(crate::error::CliError::usage(
            "main cannot become a request branch; switch to the branch that holds the work",
        )
        .into());
    }
    if let Some(request_id) = branch_config_value(git_repo, &branch, REQUEST_ID_KEY)? {
        return Err(crate::error::CliError::usage(format!(
            "branch '{branch}' already belongs to request {request_id}"
        ))
        .into());
    }
    if is_ancestor(git_repo, base_oid, "HEAD")? {
        return Ok((branch, base_oid.to_string()));
    }
    if may_trail_base && let Some(fork) = mergeable_fork(git_repo, base_oid)? {
        return Ok((branch, fork));
    }
    Err(crate::error::CliError::usage(format!(
        "branch '{branch}' does not contain the selected base at {}; run `git rebase {rebase_onto}`, then retry",
        short_oid(base_oid)
    ))
    .into())
}

fn mergeable_fork(git_repo: &GitRepo, main: &str) -> anyhow::Result<Option<String>> {
    let Ok(fork) = git_line(git_repo, &["merge-base", main, "HEAD"]) else {
        return Ok(None);
    };
    let count = |args: &[&str]| -> anyhow::Result<usize> {
        let args = [&["rev-list", "--count"], args].concat();
        Ok(git_line(git_repo, &args)?.parse()?)
    };
    let own = ["HEAD", "--not", main];
    let other_mains = ["--glob=refs/remotes/*/main", "--glob=refs/remotes/*/HEAD"];
    let carries_another_main = count(&own)? != count(&[&own[..], &other_mains].concat())?;
    if carries_another_main || count(&[main, "--not", &fork])? > MAX_COMMITS_BEHIND_MAIN {
        return Ok(None);
    }
    let merged = git_output_in_repo(git_repo, &["merge-tree", "--write-tree", main, "HEAD"])?;
    Ok(merged.status.success().then_some(fork))
}

pub(super) fn request_remote_ref(remote: &str, request_name: &str) -> String {
    format!("refs/remotes/{remote}/{request_name}")
}

pub(super) fn known_request_id(
    checkout: Option<&GitSnapshot>,
    target: &ScopeRemote,
    selector: Option<String>,
) -> Option<String> {
    if let Some(selector) = normalized_optional_arg(selector) {
        return selector.starts_with("req_").then_some(selector);
    }
    let checkout = checkout?;
    let attached = request_attachment(checkout, checkout.branch()?)?;
    (attached.owner == Some(target.owner.as_str()) && attached.repo == Some(target.repo.as_str()))
        .then(|| attached.id.to_string())
}

fn normalized_optional_arg(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}
pub(super) fn require_git_remote(context: &RequestContext) -> anyhow::Result<()> {
    if context.target.remote.is_empty() {
        return Err(crate::error::CliError::usage(
            "this operation requires a configured Scope Git remote; pass --remote <name>",
        )
        .into());
    }
    Ok(())
}
