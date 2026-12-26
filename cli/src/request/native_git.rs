use super::*;
use crate::{
    api::{
        Bearer, RequestDetailResponse, RequestStateResponse, RequestSummaryResponse,
        get_request_state,
    },
    display::terminal_text,
    error::CliError,
    git_repo::{
        StaleRefLease, active_rebase_branch, branch_config_value, current_branch, git_line,
        git_output_in_repo, is_ancestor, push_head_to_ref_with_bearer, rebase_layer,
        rebase_original_head, require_rebase_ready, resume_rebase, set_branch_config_value,
        tree_oid, unset_branch_config_value,
    },
};
use outcome::{CheckoutResult, RestackResult};
use scope_api_contract::{RequestBase, RequestState};
use stack::SelectedBase;

mod fetch;
use fetch::{fetch_main_with_request, fetch_request, request_refs, require_request, view_url};
mod recorded;
use recorded::restore_recorded_commit;

const BASE_KEY: &str = "scopeRequestBaseOid";
const RESTACK_FROM_KEY: &str = "scopeRequestRestackFrom";
const RESTACK_ONTO_KEY: &str = "scopeRequestRestackOnto";
const RESTACK_BASE_KEY: &str = "scopeRequestRestackBase";
const REVISION_KEY: &str = "scopeRequestRevision";
const PUSHED_KEY: &str = "scopePushedLocal";

fn has_changes(repo: &GitRepo, fork: &str, head: &str) -> anyhow::Result<bool> {
    Ok(!try_run_git_in_repo(
        repo,
        &["diff", "--quiet", fork, head],
    )?)
}

pub(super) fn parent_base(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: &local::RequestContext,
    selector: String,
    view: Option<&ViewId>,
) -> anyhow::Result<(RequestSummaryResponse, RequestBase, String)> {
    let id = request_id_for_context(api, context, Some(selector))?;
    let parent = get_request(api, api_target(context, &id))?.request;
    if parent.state != RequestState::Open {
        return Err(CliError::usage("the parent request must be Open").into());
    }
    if view.is_some_and(|view| view != &parent.view) {
        return Err(CliError::usage("stacked requests require the same view").into());
    }
    let revision_id = stack::current_revisions(api, context, &id)?
        .review_revision_id
        .context("the parent has no saved revision")?;
    let change = change::request_change(&parent)?.clone();
    let oid = require_request(repo, context, &parent.view, &change.branch_name, api.bearer)?;
    let base = RequestBase::Request {
        request_id: id,
        revision_id,
        head_oid: change.head_oid,
    };
    Ok((parent, base, oid))
}

fn local_parent(
    repo: &GitRepo,
    parent_id: &str,
    parent_tip: &str,
) -> anyhow::Result<Option<String>> {
    let linked = git_output_in_repo(
        repo,
        &[
            "config",
            "--local",
            "--get-regexp",
            r"^branch\..*\.scoperequestid$",
        ],
    )?;
    let wanted = tree_oid(repo, parent_tip)?;
    for line in String::from_utf8_lossy(&linked.stdout).lines() {
        let Some((key, id)) = line.split_once(' ') else {
            continue;
        };
        let Some(branch) = key
            .strip_prefix("branch.")
            .and_then(|key| key.strip_suffix(".scoperequestid"))
            .filter(|_| id == parent_id)
        else {
            continue;
        };
        let pushed = branch_config_value(repo, branch, PUSHED_KEY)?;
        let tip = git_line(
            repo,
            &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
        )
        .ok();
        for candidate in pushed.into_iter().chain(tip) {
            if is_ancestor(repo, &candidate, "HEAD")? && tree_oid(repo, &candidate)? == wanted {
                return Ok(Some(candidate));
            }
        }
    }
    Ok(None)
}

pub(super) fn replay_onto_parent(
    repo: &GitRepo,
    parent_id: &str,
    parent_tip: &str,
) -> anyhow::Result<()> {
    let branch = current_branch(repo)?;
    if branch == crate::push::DEFAULT_SCOPE_BRANCH
        || branch_config_value(repo, &branch, local::REQUEST_ID_KEY)?.is_some()
        || is_ancestor(repo, parent_tip, "HEAD")?
    {
        return Ok(());
    }
    let Some(local_tip) = local_parent(repo, parent_id, parent_tip)? else {
        return Ok(());
    };
    require_rebase_ready(repo, &branch, &local_tip, &head_oid(repo)?)?;
    let output = rebase_layer(repo, parent_tip, &local_tip, &branch)?;
    if !output.status.success() {
        resume_rebase(repo, true)?;
        return Err(CliError::conflict(format!(
            "could not move {branch} onto the parent request's Scope commit {}: {}",
            short_oid(parent_tip),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
        .into());
    }
    Ok(())
}

fn current_base(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: &local::RequestContext,
    request: &RequestSummaryResponse,
) -> anyhow::Result<(String, Option<String>)> {
    match &change::request_change(request)?.base {
        RequestBase::Request { request_id, .. } => {
            let parent = get_request(api, api_target(context, request_id))?.request;
            let name = change::request_change(&parent)?.branch_name.clone();
            let oid = require_request(repo, context, &parent.view, &name, api.bearer)?;
            Ok((oid, Some(name)))
        }
        RequestBase::Main { .. } => Ok((
            refresh_main_projection(repo, &context.target, &request.view, api.bearer)?,
            None,
        )),
    }
}

type PushedState = anyhow::Result<RequestStateResponse>;

fn unchanged_since_last_push(
    repo: &GitRepo,
    branch: &str,
    head_oid: &str,
    fetched: Option<&str>,
) -> anyhow::Result<bool> {
    if let Some(seen) = branch_config_value(repo, branch, REVISION_KEY)? {
        return Ok(seen == head_oid);
    }
    let pushed = branch_config_value(repo, branch, PUSHED_KEY)?;
    let (Some(pushed), Some(fetched)) = (pushed, fetched) else {
        return Ok(true);
    };
    let revision = |oid: &str| git_line(repo, &["show", "--no-patch", "--format=%T%n%B", oid]);
    Ok(revision(&pushed)? == revision(fetched)?)
}

fn push_ref(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (branch, head, fork): (&str, &str, &str),
    (fetched_tip, headers): (Option<String>, &[String]),
) -> anyhow::Result<PushedState> {
    let change = change::request_change(request)?;
    let name = &change.branch_name;
    let first_push_onto_main = change.pushed_at_unix.is_none()
        && matches!(change.base, RequestBase::Main { .. })
        && headers.is_empty();
    let had_tip = fetched_tip.is_some();
    let fetched = if had_tip || first_push_onto_main {
        fetched_tip
    } else {
        fetch_request(repo, context, &request.view, name, api.bearer)?
    };
    let fresh = get_request(api, api_target(context, &request.id))?.request;
    let fresh_head = change::request_change(&fresh)?.head_oid.as_str();
    if !unchanged_since_last_push(repo, branch, fresh_head, fetched.as_deref())? {
        return Err(local::request_moved_on_server().into());
    }
    let pushed = push_head_to_ref_with_bearer(
        &view_url(context, &request.view),
        head,
        &format!("refs/requests/{name}"),
        fetched.as_deref().unwrap_or_default(),
        api.bearer,
        headers,
    );
    if had_tip && matches!(&pushed, Err(error) if error.is::<StaleRefLease>()) {
        let pushed = (branch, head, fork);
        return push_ref(repo, api, (context, request), pushed, (None, headers));
    }
    pushed.map_err(|error| local::request_push_error(error, &request.id))?;
    Ok(record_push(
        repo,
        api,
        (context, request),
        (branch, head, fork),
    ))
}

fn record_push(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (branch, head, fork): (&str, &str, &str),
) -> PushedState {
    set_branch_config_value(repo, branch, PUSHED_KEY, head)?;
    set_branch_config_value(repo, branch, BASE_KEY, fork)?;
    unset_branch_config_value(repo, branch, REVISION_KEY)?;
    let state = get_request_state(api, api_target(context, &request.id))?;
    let revision = &change::request_change(&state.detail.request)?.head_oid;
    set_branch_config_value(repo, branch, REVISION_KEY, revision.as_str())?;
    Ok(state)
}

pub(super) fn publish_start(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: &local::RequestContext,
    request: &RequestSummaryResponse,
    (branch, base, head): (&str, &str, &str),
) -> anyhow::Result<anyhow::Result<RequestDetailResponse>> {
    let revision = &change::request_change(request)?.head_oid;
    set_branch_config_value(repo, branch, REVISION_KEY, revision.as_str())?;
    let fork = git_line(repo, &["merge-base", base, head])?;
    set_branch_config_value(repo, branch, BASE_KEY, &fork)?;
    if has_changes(repo, &fork, head)? {
        let pushed = push_ref(
            repo,
            api,
            (context, request),
            (branch, head, &fork),
            (None, &[]),
        )?;
        return Ok(pushed.map(|state| state.detail));
    }
    Ok(get_request(api, api_target(context, &request.id)))
}

pub(super) fn push_revision(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: &local::RequestContext,
    detail: &RequestDetailResponse,
    (branch, head): (&str, &str),
) -> anyhow::Result<PushedState> {
    let request = &detail.request;
    let recorded = restore_recorded_commit(repo, context, branch, detail)
        .ok()
        .flatten();
    if let Some(target) = branch_config_value(repo, branch, RESTACK_BASE_KEY)? {
        let onto = branch_config_value(repo, branch, BASE_KEY)?.context(
            "this branch has no recorded request base; run scope request restack --onto again",
        )?;
        let pushed = (branch, head, onto.as_str());
        let state = push_reparented(repo, api, (context, request), pushed, (&target, recorded))?;
        unset_branch_config_value(repo, branch, RESTACK_BASE_KEY)?;
        return Ok(state);
    }
    let fetched = match recorded {
        Some(_) => None,
        None => fetch_main_with_request(repo, context, request, api.bearer)?,
    };
    let (base, parent, fetched_tip) = match fetched {
        Some((main, tip)) => (main, None, Some(tip)),
        None => {
            let (base, parent) = current_base(repo, api, context, request)?;
            (base, parent, recorded)
        }
    };
    if let Some(parent) = &parent
        && !is_ancestor(repo, &base, head)?
    {
        return Err(CliError::conflict(format!(
            "this branch does not contain the latest revision of request {parent} ({}); run scope request restack, then push again",
            short_oid(&base)
        ))
        .into());
    }
    let fork = git_line(repo, &["merge-base", &base, head])?;
    if !has_changes(repo, &fork, head)? {
        return Err(CliError::usage(
            "the branch has no changes on top of its base; commit changes before pushing",
        )
        .into());
    }
    push_ref(
        repo,
        api,
        (context, request),
        (branch, head, &fork),
        (fetched_tip, &[]),
    )
}

fn reparent_target(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    onto: &str,
) -> anyhow::Result<(SelectedBase, String)> {
    if onto == "main" {
        let tip = refresh_main_projection(repo, &context.target, &request.view, api.bearer)?;
        let review_base_oid = crate::api::GitOid::try_from(tip.as_str())
            .map_err(|_| anyhow::anyhow!("main is not at a Git commit id: {tip}"))?;
        let base = RequestBase::Main { review_base_oid };
        let selected = SelectedBase {
            base,
            parent_base_version: None,
        };
        return Ok((selected, tip));
    }
    let (parent, base, tip) =
        parent_base(repo, api, context, onto.to_string(), Some(&request.view))?;
    let parent_base_version = Some(change::request_change(&parent)?.base_version);
    let selected = SelectedBase {
        base,
        parent_base_version,
    };
    Ok((selected, tip))
}

fn push_reparented(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (branch, head, onto): (&str, &str, &str),
    (target, recorded): (&str, Option<String>),
) -> anyhow::Result<PushedState> {
    let (selected, tip) = reparent_target(repo, api, (context, request), target)?;
    if tip != onto {
        return Err(CliError::conflict(format!(
            "{target} moved to {} during the restack; run scope request restack --onto {target} again",
            short_oid(&tip)
        ))
        .into());
    }
    let fork = git_line(repo, &["merge-base", &tip, head])?;
    if !has_changes(repo, &fork, head)? {
        return Err(CliError::usage(
            "the branch has no changes on top of its new base; commit changes before pushing",
        )
        .into());
    }
    let headers = stack::publication_headers(request, &selected)?;
    push_ref(
        repo,
        api,
        (context, request),
        (branch, head, &fork),
        (recorded, &headers),
    )
}

fn checkout_target(
    repo: &GitRepo,
    (branch, linked): (&str, bool),
    (local, fetched): (&str, &str),
    current: bool,
) -> anyhow::Result<String> {
    if local == fetched || (linked && is_ancestor(repo, local, fetched)?) {
        return Ok(fetched.to_string());
    }
    let pushed = branch_config_value(repo, branch, PUSHED_KEY)?;
    if pushed.as_deref() != Some(local) || !(linked || current) {
        return Err(CliError::usage(format!(
            "local branch '{branch}' has unpublished or diverged commits; choose a new --branch to preserve it"
        ))
        .into());
    }
    if current && tree_oid(repo, local)? == tree_oid(repo, fetched)? {
        return Ok(local.to_string());
    }
    Ok(fetched.to_string())
}

pub(super) fn checkout(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: local::RequestContext,
    request: RequestSummaryResponse,
    branch: Option<String>,
) -> anyhow::Result<RequestCommandOutcome> {
    let change = change::request_change(&request)?.clone();
    let name = change.branch_name.clone();
    let branch = branch.unwrap_or_else(|| name.clone());
    if !git_output_in_repo(repo, &["check-ref-format", "--branch", &branch])?
        .status
        .success()
    {
        return Err(CliError::usage("invalid local branch name").into());
    }
    let local_ref = format!("refs/heads/{branch}");
    let exists = try_run_git_in_repo(repo, &["show-ref", "--verify", "--quiet", &local_ref])?;
    let linked = branch_config_value(repo, &branch, local::REQUEST_ID_KEY)?;
    if exists && linked.as_deref().is_some_and(|id| id != request.id) {
        return Err(CliError::usage(format!(
            "local branch '{branch}' is linked to another request; choose a new name with --branch"
        ))
        .into());
    }
    let fetched = require_request(repo, &context, &request.view, &name, api.bearer)?;
    let head = if exists {
        let local = git_line(repo, &["rev-parse", "--verify", &local_ref])?;
        let seen = branch_config_value(repo, &branch, REVISION_KEY)?;
        let current = seen.as_deref() == Some(change.head_oid.as_str());
        let target = checkout_target(
            repo,
            (&branch, linked.is_some()),
            (&local, &fetched),
            current,
        )?;
        run_git_in_repo(repo, &["switch", "--quiet", &branch])?;
        if target != local {
            run_git_in_repo(repo, &["reset", "--quiet", "--keep", &target])?;
        }
        target
    } else {
        run_git_in_repo(
            repo,
            &["switch", "--quiet", "--no-track", "-c", &branch, &fetched],
        )?;
        fetched.clone()
    };
    store_request_metadata(repo, &branch, &context, &request)?;
    if head == fetched {
        set_branch_config_value(repo, &branch, PUSHED_KEY, &fetched)?;
    }
    set_branch_config_value(repo, &branch, REVISION_KEY, change.head_oid.as_str())?;
    let keep_existing_base =
        head != fetched && branch_config_value(repo, &branch, BASE_KEY)?.is_some();
    match current_base(repo, api, &context, &request) {
        Ok((base, _)) if !keep_existing_base || is_ancestor(repo, &base, &head)? => {
            let fork = git_line(repo, &["merge-base", &base, &head])?;
            set_branch_config_value(repo, &branch, BASE_KEY, &fork)?;
        }
        Err(_) if !keep_existing_base => unset_branch_config_value(repo, &branch, BASE_KEY)?,
        Ok(_) | Err(_) => {}
    }
    Ok(RequestCommandOutcome::new(
        "request.checkout",
        CheckoutResult {
            repo: context.repo,
            request,
            branch: branch.clone(),
            head_oid: head.clone(),
        },
        vec![format!(
            "Checked out request {} on {branch} ({})",
            terminal_text(&name),
            short_oid(&head)
        )],
    ))
}

fn selects_base(
    api: ApiSession<'_>,
    context: &local::RequestContext,
    base: &RequestBase,
    onto: &str,
) -> anyhow::Result<bool> {
    let RequestBase::Request { request_id, .. } = base else {
        return Ok(onto == "main");
    };
    if onto == request_id {
        return Ok(true);
    }
    let parent = get_request(api, api_target(context, request_id))?.request;
    Ok(parent.handle == onto
        || parent
            .change
            .is_some_and(|change| change.branch_name == onto))
}

fn restack_outcome(
    context: &local::RequestContext,
    (request, selected_base): (&RequestSummaryResponse, Option<RequestBase>),
    (branch, original_head, backup_ref): (String, String, String),
    status: &'static str,
    head: String,
) -> anyhow::Result<RequestCommandOutcome> {
    let base = change::request_change(request)?.base.clone();
    let lines = vec![
        format!("Request {} restack: {status}", request.id),
        format!("Branch {branch} is at {}", short_oid(&head)),
    ];
    let result = RestackResult {
        request_id: request.id.clone(),
        branch,
        status,
        head_oid: head,
        original_head_oid: original_head,
        selected_base: selected_base.unwrap_or_else(|| base.clone()),
        original_base: base,
        backup_ref,
        remote: context.target.remote.clone(),
    };
    Ok(RequestCommandOutcome::new("request.restack", result, lines))
}

fn attached_request(
    api: ApiSession<'_>,
    context: &local::RequestContext,
    branch: &str,
) -> anyhow::Result<RequestDetailResponse> {
    let id = local::attached_request_id(branch, context)?;
    let detail = get_request(api, api_target(context, &id))?;
    if !detail.request.permissions.can_push_branch {
        return Err(CliError::new(ErrorResponse::new(
            ErrorCode::Forbidden,
            "you cannot restack this request",
        ))
        .into());
    }
    Ok(detail)
}

pub(super) fn restack(
    repo: &GitRepo,
    api: ApiSession<'_>,
    context: local::RequestContext,
    branch: String,
    onto: Option<String>,
) -> anyhow::Result<RequestCommandOutcome> {
    let detail = attached_request(api, &context, &branch)?;
    let request = &detail.request;
    let base = &change::request_change(request)?.base;
    let target = match onto {
        Some(onto) if !selects_base(api, &context, base, &onto)? => Some(onto),
        _ => None,
    };
    let head = head_oid(repo)?;
    let new_base = match &target {
        Some(target) => reparent_target(repo, api, (&context, request), target)?.1,
        None => current_base(repo, api, &context, request)?.0,
    };
    let old_base = match (branch_config_value(repo, &branch, BASE_KEY)?, &target) {
        (Some(base), _) => base,
        (None, None) => git_line(repo, &["merge-base", &new_base, &head])?,
        (None, Some(_)) => {
            return Err(CliError::usage(
                "this branch has no recorded request base; run scope request checkout, then restack",
            )
            .into());
        }
    };
    if target.is_none() && (old_base == new_base || is_ancestor(repo, &new_base, &head)?) {
        return restack_outcome(
            &context,
            (request, None),
            (branch, head.clone(), String::new()),
            "up_to_date",
            head,
        );
    }
    require_rebase_ready(repo, &branch, &old_base, &head)?;
    let backup_ref = format!(
        "refs/scope/restacks/{}/{}",
        request.id,
        new_client_mutation_id("restack")?
    );
    run_git_in_repo(repo, &["update-ref", &backup_ref, &head, &"0".repeat(40)])?;
    set_branch_config_value(repo, &branch, RESTACK_FROM_KEY, &old_base)?;
    set_branch_config_value(repo, &branch, RESTACK_ONTO_KEY, &new_base)?;
    match &target {
        Some(target) => set_branch_config_value(repo, &branch, RESTACK_BASE_KEY, target)?,
        None => unset_branch_config_value(repo, &branch, RESTACK_BASE_KEY)?,
    }
    let output = rebase_layer(repo, &new_base, &old_base, &branch)?;
    if !output.status.success() {
        return Err(CliError::conflict(format!(
            "the restack stopped on a conflict; resolve and stage it, then run scope request restack --continue, or --abort to restore {}: {}",
            short_oid(&head),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
        .into());
    }
    settle_rebase(repo, &branch)?;
    finish(repo, api, (&context, &detail), (branch, head, backup_ref))
}

fn settle_rebase(repo: &GitRepo, branch: &str) -> anyhow::Result<()> {
    if let Some(onto) = branch_config_value(repo, branch, RESTACK_ONTO_KEY)? {
        set_branch_config_value(repo, branch, BASE_KEY, &onto)?;
    }
    unset_branch_config_value(repo, branch, RESTACK_FROM_KEY)?;
    unset_branch_config_value(repo, branch, RESTACK_ONTO_KEY)
}

fn finish(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, detail): (&local::RequestContext, &RequestDetailResponse),
    (branch, original_head, backup_ref): (String, String, String),
) -> anyhow::Result<RequestCommandOutcome> {
    let request = &detail.request;
    let head = head_oid(repo)?;
    let partial = |push_succeeded, error: anyhow::Error| {
        let (failed_step, failure) = if push_succeeded {
            ("refresh_request", "loading the pushed request")
        } else {
            ("push_request_head", "pushing it")
        };
        CliError::partial(
            format!(
                "restacked {branch} to {}, but {failure} failed: {error:#}. Run scope request push from {branch} to finish the restack.",
                short_oid(&head)
            ),
            serde_json::json!({
                "operation": "request.restack",
                "request_id": request.id,
                "branch": branch,
                "head_oid": head,
                "original_head_oid": original_head,
                "backup_ref": backup_ref,
                "failed_step": failed_step,
                "remote_push_confirmed": push_succeeded,
                "retry_command": ["scope", "request", "push", "--remote", context.target.remote, "--request", request.id],
            }),
        )
    };
    let published = push_revision(repo, api, context, detail, (&branch, &head))
        .map_err(|error| partial(false, error))?
        .map_err(|error| partial(true, error))?
        .detail
        .request;
    let selected = change::request_change(&published)?.base.clone();
    restack_outcome(
        context,
        (request, Some(selected)),
        (branch, original_head, backup_ref),
        "pushed",
        head,
    )
}

pub(super) fn restacking_branch(repo: &GitRepo) -> anyhow::Result<Option<String>> {
    let Some(branch) = active_rebase_branch(repo)? else {
        return Ok(None);
    };
    Ok(branch_config_value(repo, &branch, RESTACK_FROM_KEY)?.map(|_| branch))
}

pub(super) fn resume(
    repo: &GitRepo,
    api: ApiSession<'_>,
    remote: Option<&str>,
    branch: String,
    abort: bool,
) -> anyhow::Result<RequestCommandOutcome> {
    let original_head = rebase_original_head(repo)?.unwrap_or_default();
    let output = resume_rebase(repo, abort)?;
    if !output.status.success() {
        return Err(CliError::conflict(format!(
            "the restack is still stopped: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
        .into());
    }
    if abort {
        for key in [RESTACK_FROM_KEY, RESTACK_ONTO_KEY, RESTACK_BASE_KEY] {
            unset_branch_config_value(repo, &branch, key)?;
        }
    } else {
        settle_rebase(repo, &branch)?;
    }
    let context = load_context(Some(repo), api, remote)?;
    let detail = attached_request(api, &context, &branch)?;
    let names = (branch, original_head, String::new());
    if abort {
        let head = head_oid(repo)?;
        return restack_outcome(&context, (&detail.request, None), names, "aborted", head);
    }
    finish(repo, api, (&context, &detail), names)
}
