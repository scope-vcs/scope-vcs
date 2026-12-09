use super::*;
use crate::api::ApiSession;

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
    let native = native_git::is_native(&context);
    let mut native_parent = None;
    let (view, base, base_oid, rebase_onto) = if let Some(selector) = args.base.clone()
        && native
    {
        let (parent, pin, oid) =
            native_git::parent_base(git_repo, api, &context, selector, args.view.as_ref())?;
        native_parent = Some(parent.id);
        (parent.view, Some(pin), oid.clone(), oid)
    } else if let Some(selector) = args.base {
        let (parent, pin) =
            stack::current_parent(git_repo, api, &context, selector, args.view.as_ref(), None)?;
        let oid = stack::base_head(&pin.base).to_string();
        (parent.view, Some(pin.base), oid.clone(), oid)
    } else {
        let view = match &for_request {
            Some(request) => request.view.clone(),
            None => start_view(&context.repo.access, &context.views, args.view)?,
        };
        let oid = refresh_main_projection(git_repo, &context.target, &view, api.bearer)?;
        let rebase_onto = format!(
            "{}/{}",
            context.target.remote,
            crate::push::DEFAULT_SCOPE_BRANCH
        );
        (view, None, oid, rebase_onto)
    };
    let branch = if args.current_branch {
        if let Some(parent_id) = &native_parent {
            native_git::replay_onto_parent(git_repo, parent_id, &base_oid)?;
        }
        local::adoptable_current_branch(git_repo, &base_oid, &rebase_onto)?
    } else {
        name.clone()
    };
    let keeps_request_on_failure = for_request.is_some();
    let response = match for_request {
        Some(request) => attach_request_change(api, api_target(&context, &request.id), name)?,
        None => api_start_request(
            api,
            StartRequestParams {
                base,
                owner: &context.target.owner,
                repo: &context.target.repo,
                name,
                title: args.title,
                view: view.clone(),
                resolves: args.resolves,
            },
        )?,
    };
    if !args.current_branch
        && let Err(switch_error) = run_git_in_repo(
            git_repo,
            &["switch", "--quiet", "--no-track", "-c", &branch, &base_oid],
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
    if native {
        native_git::publish_start(
            git_repo,
            api,
            &context,
            &response.request,
            (&branch, &base_oid, &request_head_oid),
        )
        .map_err(|error| recover("push_request_head", error))?;
    } else {
        push_request_head(
            &context.target,
            &view,
            api.bearer,
            &request_head_oid,
            change.head_oid.as_str(),
            &response.request.id,
            &change.branch_name,
        )
        .map_err(|error| recover("push_request_head", error))?;
        if args.current_branch {
            update_request_remote_ref(
                git_repo,
                &context.target,
                &change.branch_name,
                &request_head_oid,
            )
            .map_err(|error| recover("update_remote_ref", error))?;
        } else {
            track_request_branch_ref(
                git_repo,
                &branch,
                &context.target,
                &change.branch_name,
                &request_head_oid,
            )
            .map_err(|error| {
                recovery::request_partial(
                    &context,
                    &response.request,
                    &branch,
                    "configure_tracking",
                    true,
                    error,
                )
            })?;
        }
    }
    let detail = get_request(api, api_target(&context, &response.request.id)).map_err(|error| {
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
        RequestCommandResult::Started(result),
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
    let branch = current_branch(git_repo)?;
    let request_head_oid = head_oid(git_repo)?;
    let pending = if native_git::is_native(&context) {
        if base.is_some() || base_revision.is_some() {
            return Err(crate::error::CliError::usage(
                "--base and --base-revision do not apply to native Scope VCS requests; run scope request restack to rebuild on the parent",
            )
            .into());
        }
        native_git::push_revision(
            git_repo,
            api,
            &context,
            &detail.request,
            (&branch, &request_head_oid),
        )?;
        None
    } else {
        publish_git_revision(
            git_repo,
            api,
            (&context, &detail.request),
            (&branch, &request_head_oid),
            (base, base_revision),
        )?
    };
    let recover = |stage, error| {
        recovery::request_partial(&context, &detail.request, &branch, stage, true, error)
    };
    let detail = get_request(api, api_target(&context, &request_id))
        .map_err(|error| recover("refresh_request", error))?;
    let checks = crate::api::request_checks(api, api_target(&context, &request_id))
        .map_err(|error| recover("refresh_request", error))?;
    if pending.is_some() {
        restack::state::clear(git_repo)
            .map_err(|error| recover("clear_restack_selection", error))?;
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
    };
    Ok(RequestCommandOutcome::new(
        "request.push",
        RequestCommandResult::Detail(Box::new(result)),
        human_lines,
    ))
}

fn publish_git_revision(
    git_repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &crate::api::RequestSummaryResponse),
    (branch, request_head_oid): (&str, &str),
    (base, base_revision): (Option<String>, Option<String>),
) -> anyhow::Result<Option<restack::state::PendingRestack>> {
    let current_main_oid =
        refresh_main_projection(git_repo, &context.target, &request.view, api.bearer)?;
    ensure_request_paths_allowed(
        git_repo,
        &context.views,
        request,
        &current_main_oid,
        request_head_oid,
    )?;
    let pending = restack::state::load(git_repo)?.filter(|pending| {
        pending.owner == context.target.owner
            && pending.repository == context.target.repo
            && pending.remote == context.target.remote
            && pending.request_id == request.id
    });
    if let Some(pending) = &pending
        && (pending.branch != branch || crate::git_repo::active_rebase_branch(git_repo)?.is_some())
    {
        return Err(restack::recovery(
            git_repo,
            pending,
            "verify_local_restack",
            "finish the restack on its original branch before publishing",
        ));
    }
    let selected = publication::selected_for_push(
        git_repo,
        api,
        context,
        request,
        request_head_oid,
        base.as_deref()
            .map(publication::ExplicitBase::Base)
            .or_else(|| {
                base_revision
                    .as_deref()
                    .map(publication::ExplicitBase::Revision)
            }),
        pending.as_ref(),
    )?;
    publication::publish_selected(
        git_repo,
        api,
        context,
        request,
        (branch, request_head_oid),
        selected.as_ref(),
        pending.as_ref(),
    )
    .map_err(|error| match &pending {
        Some(pending) => restack::publication_failure(git_repo, pending, error),
        None => error,
    })?;
    update_request_remote_ref(
        git_repo,
        &context.target,
        &change::request_change(request)?.branch_name,
        request_head_oid,
    )
    .map_err(|error| {
        recovery::request_partial(context, request, branch, "update_remote_ref", true, error)
    })?;
    Ok(pending)
}

pub(super) fn ensure_request_paths_allowed(
    git_repo: &GitRepo,
    views: &Views,
    request: &crate::api::RequestSummaryResponse,
    current_main_oid: &str,
    request_head_oid: &str,
) -> anyhow::Result<()> {
    let view = scope_domain::views::ViewId::from(request.view.clone());
    if &view == views.full() {
        return Ok(());
    }
    let changed_paths = request_side_changed_file_paths(
        git_repo,
        change::request_change(request)?.main_ancestor_oid.as_str(),
        current_main_oid,
        request_head_oid,
    )?;
    let protected_paths = changed_paths
        .into_iter()
        .filter_map(|path| {
            let scope_path = ScopePath::parse(format!("/{path}")).ok()?;
            is_request_protected_path(&scope_path).then_some(path)
        })
        .collect::<Vec<_>>();
    if protected_paths.is_empty() {
        return Ok(());
    }

    let message = format!(
        "{} requests cannot change maintainer-controlled paths: {}",
        views.display_name(&view),
        protected_paths.join(", ")
    );
    let response = ErrorResponse::new(ErrorCode::ProtectedPath, message)
        .with_paths(protected_paths)
        .with_instruction(
            "Move maintainer-controlled changes to a maintainer-authored change, then retry.",
        );
    Err(crate::error::CliError::new(response).into())
}
