use super::*;
use crate::api::ApiSession;
use crate::push::{SPLIT_REQUEST, refuse_unstorable_push};

pub(super) fn start_request_branch(
    git_repo: &GitRepo,
    api: ApiSession<'_>,
    args: RequestStartArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let context = load_context(Some(git_repo), api, args.remote.as_deref())?;
    local::require_git_remote(&context)?;
    let name = args.name.trim().to_string();
    scope_domain::requests::validate_chosen_request_name(&name)
        .map_err(|error| crate::error::CliError::usage(error.message))?;
    if !args.current_branch {
        let local_ref = format!("refs/heads/{name}");
        if try_run_git_in_repo(git_repo, &["show-ref", "--verify", "--quiet", &local_ref])? {
            bail!("local branch '{name}' already exists");
        }
    }
    let for_request = args
        .for_request
        .as_deref()
        .map(|reference| get_request(api, api_target(&context, reference)))
        .transpose()?
        .map(|detail| detail.request);
    let alternative = args.alternative(api, &context.target.owner, &context.target.repo)?;
    let view = alternative.as_ref().map(|a| &a.view).or(args.view.as_ref());
    let parent_id = alternative.as_ref().and_then(|a| match &a.base {
        crate::api::RequestBase::Request { request_id, .. } => Some(request_id),
        crate::api::RequestBase::Main { .. } => None,
    });
    let mut native_parent = None;
    let parent = parent_id.or(args.base.as_ref());
    let (view, base, base_oid, rebase_onto) = if let Some(selector) = parent {
        let (parent, pin, oid) =
            native_git::parent_base(git_repo, api, &context, selector.clone(), view)?;
        native_parent = Some(parent.id);
        (parent.view, Some(pin), oid.clone(), oid)
    } else {
        let view = match &for_request {
            Some(request) => request.view.clone(),
            None => start_view(&context.repo.access, &context.views, view.cloned())?,
        };
        let oid = refresh_main_projection(git_repo, &context.target, &view, api.bearer)?;
        let rebase_onto = format!(
            "{}/{}",
            context.target.remote,
            crate::push::DEFAULT_SCOPE_BRANCH
        );
        (view, None, oid, rebase_onto)
    };
    let (branch, base_oid) = if args.current_branch {
        if let Some(parent_id) = &native_parent {
            native_git::replay_onto_parent(git_repo, parent_id, &base_oid)?;
        }
        let (branch, base_oid) = local::adoptable_current_branch(
            git_repo,
            &base_oid,
            &rebase_onto,
            native_parent.is_none(),
        )?;
        let max_bytes = context.repo.max_push_bytes;
        let pushed = (Some(base_oid.as_str()), "HEAD");
        refuse_unstorable_push(git_repo, max_bytes, pushed, SPLIT_REQUEST)?;
        (branch, base_oid)
    } else {
        (name.clone(), base_oid)
    };
    let keeps_request_on_failure = for_request.is_some();
    let response = match for_request {
        Some(request) => attach_request_change(api, api_target(&context, &request.id), name)?,
        None => api_start_request(
            api,
            &context.target.owner,
            &context.target.repo,
            &args.start_input(name, view.clone(), base, alternative),
        )?,
    };
    if !args.current_branch
        && let Err(switch_error) = run_git_in_repo(
            git_repo,
            &[
                "switch",
                "--quiet",
                "--no-overwrite-ignore",
                "--no-track",
                "-c",
                &branch,
                &base_oid,
            ],
        )
    {
        if keeps_request_on_failure {
            return Err(switch_error).context(format!(
                "create local request branch failed; request {} keeps the branch name, so fix the problem and run the same command again",
                response.request.id
            ));
        }
        let cleanup = api_close_request(
            api,
            api_target(&context, &response.request.id),
            crate::api::CloseRequestQuery::default(),
        );
        return match cleanup {
            Ok(_) => Err(switch_error).context(
                "create local request branch failed; the empty request was closed and removed, so it is safe to retry",
            ),
            Err(cleanup_error) => Err(crate::error::CliError::partial(
                format!("request {} was created, but local branch creation failed ({switch_error}) and cleanup failed ({cleanup_error}); close it with `scope request close --remote {} --request {} --yes` before retrying start", response.request.id, context.target.remote, response.request.id),
                serde_json::json!({
                    "repository": format!("{}/{}", context.target.owner, context.target.repo),
                    "request_id": response.request.id,
                    "failed_step": "create_local_branch",
                    "retry_command": ["scope", "request", "close", "--remote", context.target.remote, "--request", response.request.id, "--yes"],
                }),
            ).into()),
        };
    }
    let recover = |stage, error| {
        recovery::request_partial(&context, &response.request, &branch, stage, false, error)
    };
    let change = change::request_change(&response.request)
        .map_err(|error| recover("read_request_change", error))?;
    store_request_metadata(git_repo, &branch, &context, &response.request)
        .map_err(|error| recover("save_local_metadata", error))?;
    let request_head_oid = head_oid(git_repo).map_err(|error| recover("read_local_head", error))?;
    let detail = native_git::publish_start(
        git_repo,
        api,
        &context,
        &response.request,
        (&branch, &base_oid, &request_head_oid),
    )
    .map_err(|error| recover("push_request_head", error))?
    .map_err(|error| {
        recovery::request_partial(
            &context,
            &response.request,
            &branch,
            "refresh_request",
            true,
            error,
        )
    })?;

    let mut human_lines = repo_access_lines(&context.repo);
    human_lines.extend([
        format!(
            "Started request {} ({}) on branch {branch} from {} ({})",
            response.request.handle,
            response.request.id,
            view_label(&context.views, &view),
            short_oid(&base_oid)
        ),
        "Next: commit changes, then run scope request push".to_string(),
        format!("Remote: {}/{}", context.target.remote, change.branch_name),
        "Useful while working: scope pull, scope request status".to_string(),
    ]);
    let result = StartResult {
        repo: context.repo,
        request: detail.request,
        branch,
        base_oid,
        remote: context.target.remote,
    };
    Ok(RequestCommandOutcome::new(
        "request.start",
        result,
        human_lines,
    ))
}

pub(super) fn push_request_branch(
    git_repo: &GitRepo,
    api: ApiSession<'_>,
    remote: Option<String>,
    request_id: Option<String>,
    base: Option<String>,
    base_revision: Option<String>,
) -> anyhow::Result<RequestCommandOutcome> {
    if !crate::execution::json() {
        warn_if_dirty_working_tree(git_repo)?;
    }
    let context = load_context(Some(git_repo), api, remote.as_deref())?;
    local::require_git_remote(&context)?;
    let request_id = request_id_for_context(api, &context, request_id)?;
    let detail = get_request(api, api_target(&context, &request_id))?;
    change::request_change(&detail.request)?;
    if !detail.request.permissions.can_push_branch {
        return Err(crate::error::CliError::new(ErrorResponse::new(
            ErrorCode::Forbidden,
            format!(
                "request {} cannot be pushed by this user",
                detail.request.id
            ),
        ))
        .into());
    }
    let (branch, request_head_oid) = branch_and_head(git_repo)?;
    if base.is_some() || base_revision.is_some() {
        return Err(crate::error::CliError::usage(
            "--base and --base-revision do not apply to native Scope VCS requests; run scope request restack to rebuild on the parent",
        )
        .into());
    }
    let pushed = native_git::push_revision(
        git_repo,
        api,
        &context,
        &detail,
        (&branch, &request_head_oid),
    )?;
    let recover = |stage, error| {
        recovery::request_partial(&context, &detail.request, &branch, stage, true, error)
    };
    let crate::api::RequestStateResponse {
        detail, mut checks, ..
    } = pushed.map_err(|error| recover("refresh_request", error))?;
    if checks.state.is_none() && !crate::execution::json() {
        checks = crate::api::request_checks(api, api_target(&context, &detail.request.id))
            .map_err(|error| recover("refresh_request", error))?;
    }
    let mut human_lines = repo_access_lines(&context.repo);
    human_lines.extend(request_detail_lines(&detail, &context.views));
    human_lines.extend(super::render::github_delivery_lines(&checks));
    let result = DetailResult {
        repo: context.repo,
        detail,
        activity: None,
        auto_merge: None,
        review_bots: None,
        dependencies: None,
    };
    Ok(RequestCommandOutcome::new(
        "request.push",
        result,
        human_lines,
    ))
}
