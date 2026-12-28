use super::*;
use crate::api::{
    ApiSession, RepositoryDependencyCheckStatus, RepositoryRequestDependencyDiffResponse,
};
use crate::display::terminal_text;
pub(super) fn load_exact_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<(
    local::RequestContext,
    String,
    crate::api::RequestDetailResponse,
)> {
    let context = load_context(git_repo, api, target.remote.as_deref())?;
    let request_id = request_id_for_context(api, &context, target.request)?;
    let detail = get_request(api, api_target(&context, &request_id))?;
    Ok((context, request_id, detail))
}

pub(super) fn api_target<'a>(
    context: &'a local::RequestContext,
    request_id: &'a str,
) -> RequestTarget<'a> {
    RequestTarget {
        owner: &context.target.owner,
        repo: &context.target.repo,
        request_id,
    }
}

pub(super) fn ask_for_change(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestAskArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let text_markdown = text::discussion_body(args.body, args.body_file)?;
    let context = load_context(git_repo, api, args.remote.as_deref())?;
    let response = crate::api::create_request_ask(
        api,
        &context.target.owner,
        &context.target.repo,
        &crate::api::CreateRequestAskRequest {
            title: args.title,
            text_markdown,
            view: args.view,
        },
    )?;
    let request = &response.request;
    let human_lines = vec![
        format!(
            "Asked {} ({}) in the {} view — {}",
            terminal_text(&request.handle),
            terminal_text(&request.id),
            render::view_name(&context.views, &request.view),
            terminal_text(&request.title)
        ),
        format!("Next: {}", change::start_for_command(request)),
    ];
    Ok(RequestCommandOutcome::new(
        "request.ask",
        MutationResult {
            repo: context.repo,
            response,
            attachments: Vec::new(),
        },
        human_lines,
    ))
}

pub(super) fn submit_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
    yes: bool,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, before) = load_exact_request(git_repo, api, target)?;
    require_confirmation("Submit this request to its maintainers", yes)?;
    let target = api_target(&context, &request_id);
    let response = api_submit_request(api, target).or_else(|error| {
        if !matches!(
            crate::error::response(&error).code,
            ErrorCode::ServiceUnavailable | ErrorCode::RequestTimeout
        ) {
            return Err(error);
        }
        confirmed_submission(api, target, &before.request).ok_or(error)
    })?;
    let mut human_lines = request_mutation_receipt_lines("Submitted", &response);
    if !crate::execution::json() {
        match crate::api::request_checks(api, target) {
            Ok(checks) => human_lines.extend(super::render::github_delivery_lines(&checks)),
            Err(error) => human_lines.push(format!(
                "Could not confirm GitHub delivery. Run `scope request ci --request {}`.\n{}",
                terminal_text(&request_id),
                terminal_text(&error.to_string())
            )),
        }
    }
    Ok(RequestCommandOutcome::new(
        "request.submit",
        MutationResult {
            repo: context.repo,
            response,
            attachments: Vec::new(),
        },
        human_lines,
    ))
}

fn confirmed_submission(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    before: &crate::api::RequestSummaryResponse,
) -> Option<crate::api::RequestMutationResponse> {
    if !before.permissions.can_submit || before.submitted_at_unix.is_some() {
        return None;
    }
    let head = &before.change.as_ref()?.head_oid;
    let request = get_request(api, target).ok()?.request;
    (request.id == before.id
        && request.state == crate::api::RequestState::Open
        && request.submitted_at_unix.is_some()
        && &request.change.as_ref()?.head_oid == head)
        .then_some(crate::api::RequestMutationResponse { request })
}

pub(super) fn reopen_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let context = load_context(git_repo, api, target.remote.as_deref())?;
    let request_id = request_id_for_context(api, &context, target.request)?;
    let response = crate::api::reopen_request(api, api_target(&context, &request_id))?;
    let human_lines = request_mutation_receipt_lines("Reopened", &response);
    Ok(RequestCommandOutcome::new(
        "request.reopen",
        MutationResult {
            repo: context.repo,
            response,
            attachments: Vec::new(),
        },
        human_lines,
    ))
}

pub(super) fn edit_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestEditArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let supplied_description = args.description_file.map(text::read_markdown).transpose()?;
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let target = api_target(&context, &request_id);
    let links = crate::api::EditRequestLinksRequest {
        resolve: args.resolves,
        stop_resolving: args.stop_resolving,
    };
    let edits_links = !links.resolve.is_empty() || !links.stop_resolving.is_empty();
    let edits_identity = args.title.is_some()
        || supplied_description.is_some()
        || !args.attachments.paths.is_empty();
    let (response, attachments, human_lines) = if edits_identity {
        let (response, attachments, mut human_lines) = edit_request_identity_command(
            api,
            target,
            &before,
            args.title,
            supplied_description,
            args.attachments,
        )?;
        if edits_links {
            let retry = links_retry_command(target, &links);
            let linked = crate::api::edit_request_links(api, target, links)
                .map_err(|error| links_not_saved(&request_id, retry, error))?;
            human_lines.extend(render::links_lines(&linked));
        }
        (response, attachments, human_lines)
    } else {
        let linked = crate::api::edit_request_links(api, target, links)?;
        let link_lines = render::links_lines(&linked);
        let response = crate::api::RequestMutationResponse {
            request: linked.request,
        };
        let mut human_lines = request_mutation_receipt_lines("Edited request", &response);
        human_lines.extend(link_lines);
        (response, Vec::new(), human_lines)
    };
    Ok(RequestCommandOutcome::new(
        "request.edit",
        MutationResult {
            repo: context.repo,
            response,
            attachments,
        },
        human_lines,
    ))
}

fn links_retry_command(
    target: RequestTarget<'_>,
    links: &crate::api::EditRequestLinksRequest,
) -> Vec<String> {
    let repository = format!("{}/{}", target.owner, target.repo);
    [
        "scope",
        "--repo",
        &repository,
        "request",
        "edit",
        "--request",
    ]
    .into_iter()
    .chain([target.request_id])
    .chain(links.resolve.iter().flat_map(|named| ["--resolves", named]))
    .chain(
        links
            .stop_resolving
            .iter()
            .flat_map(|named| ["--stop-resolving", named]),
    )
    .map(str::to_string)
    .collect()
}

fn links_not_saved(request_id: &str, retry: Vec<String>, cause: anyhow::Error) -> anyhow::Error {
    crate::error::CliError::partial(
        format!(
            "the title, description, and attachments given for request {request_id} were saved, but what it resolves was not changed: {cause:#}. Retry only that part with `{}`",
            retry.join(" ")
        ),
        serde_json::json!({
            "operation": "request.edit",
            "request_id": request_id,
            "identity_saved": true,
            "failed_step": "edit_links",
            "retry_command": retry,
        }),
    )
    .into()
}

type IdentityEdit = (
    crate::api::RequestMutationResponse,
    Vec<scope_api_contract::attachments::RequestAttachmentResponse>,
    Vec<String>,
);

fn edit_request_identity_command(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    before: &crate::api::RequestDetailResponse,
    title: Option<String>,
    supplied_description: Option<String>,
    attachments: args::RequestAttachmentArgs,
) -> anyhow::Result<IdentityEdit> {
    let has_attachments = !attachments.paths.is_empty();
    let uploaded = attachments::upload(
        api,
        target,
        scope_api_contract::attachments::RequestAttachmentTargetInput {
            kind: scope_api_contract::attachments::RequestAttachmentTargetKind::Description,
            discussion_id: None,
        },
        attachments.paths,
    )?;
    let description = if has_attachments {
        let base =
            supplied_description.unwrap_or_else(|| before.request.description_markdown.clone());
        let existing = scope_domain::requests::attachments::request_attachment_references(&base)
            .context("inspect existing request attachment references")?;
        Some(text::append_attachment_references(
            base,
            uploaded
                .attachments
                .iter()
                .filter(|attachment| !existing.contains(&attachment.id))
                .map(attachments::markdown_reference),
        ))
    } else {
        supplied_description
    };
    let response = edit_request_identity(
        api,
        target,
        &crate::api::EditRequestIdentityRequest {
            title,
            description_markdown: description,
            expected_description_markdown: has_attachments
                .then(|| before.request.description_markdown.clone()),
        },
    )?;
    let mut human_lines = request_mutation_receipt_lines("Edited request", &response);
    human_lines.extend(attachment_receipt_lines(&uploaded.attachments));
    let attachments = uploaded.complete_saved(
        api,
        target,
        attachments.wait,
        None,
        serde_json::json!({
            "operation": "request.edit",
            "saved": true,
            "request_id": target.request_id,
            "request": &response.request,
        }),
    )?;
    Ok((response, attachments, human_lines))
}

pub(super) fn attachment_receipt_lines(
    attachments: &[scope_api_contract::attachments::RequestAttachmentResponse],
) -> Vec<String> {
    attachments
        .iter()
        .map(|attachment| {
            format!(
                "Attached {} · {}",
                terminal_text(&attachment.filename),
                terminal_text(&attachment.id)
            )
        })
        .collect()
}

fn exact_handle(handle: String) -> anyhow::Result<String> {
    let handle = handle.trim().strip_prefix('@').unwrap_or(handle.trim());
    if handle.is_empty() {
        bail!("an exact Scope handle is required");
    }
    Ok(handle.to_string())
}

pub(super) fn invite_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
    handle: String,
    invite: bool,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let handle = exact_handle(handle)?;
    let (command, response, human_line) = if invite {
        let response = add_request_invitee(api, api_target(&context, &request_id), handle)?;
        let human_line = invitee_added_receipt(&response);
        ("request.invite", response, human_line)
    } else {
        let response = remove_request_invitee(api, api_target(&context, &request_id), handle)?;
        let human_line = invitee_removed_receipt(&response);
        ("request.uninvite", response, human_line)
    };
    Ok(RequestCommandOutcome::new(
        command,
        RepoResponse {
            repo: context.repo,
            response,
        },
        vec![human_line],
    ))
}

pub(super) fn leave_invited_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let response = leave_request(api, api_target(&context, &request_id))?;
    let human_line = leave_receipt(&request_id, &response);
    Ok(RequestCommandOutcome::new(
        "request.leave",
        TargetResponse {
            repo: context.repo,
            request_id,
            response,
        },
        vec![human_line],
    ))
}

pub(super) fn merge_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestMergeArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let head_oid = change::request_change(&before.request)?.head_oid.clone();
    if !args.cancel_auto
        && let Some(refusal) = super::render::conflict_refusal(&before.request)
    {
        return Err(crate::error::CliError::conflict(refusal).into());
    }
    let alternatives = before
        .links
        .alternatives
        .into_iter()
        .filter(|a| a.state == Some(crate::api::RequestState::Open))
        .collect::<Vec<_>>();
    if args.auto && !alternatives.is_empty() {
        return Err(crate::error::CliError::conflict(
            "Choose and merge one approach manually while alternatives are open.",
        )
        .into());
    }
    if args.auto || args.cancel_auto {
        return update_request_auto_merge(
            api,
            context,
            request_id,
            before.request.handle,
            args.auto,
            args.yes,
        );
    }
    let mut prompt = format!(
        "Merge request {} into main",
        terminal_text(&before.request.handle)
    );
    if !alternatives.is_empty() {
        let handles = alternatives
            .iter()
            .map(|a| terminal_text(&a.handle))
            .collect::<Vec<_>>()
            .join(", ");
        prompt.push_str(&format!(" and close the other approaches ({handles})"));
    }
    require_confirmation(&prompt, args.yes)?;
    let expected_alternative_revision_ids = alternatives
        .iter()
        .map(|alternative| alternative.revision_id.clone())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            crate::error::CliError::conflict("Refresh the alternatives before merging.")
        })?;
    let response = merge_request(
        api,
        api_target(&context, &request_id),
        head_oid,
        expected_alternative_revision_ids,
    )?;
    let mut human_lines = request_mutation_receipt_lines("Merged", &response);
    human_lines.extend(
        alternatives
            .iter()
            .map(|other| format!("Closed alternative {}", terminal_text(&other.handle))),
    );
    Ok(RequestCommandOutcome::new(
        "request.merge",
        MutationResult {
            repo: context.repo,
            response,
            attachments: Vec::new(),
        },
        human_lines,
    ))
}

fn update_request_auto_merge(
    api: ApiSession<'_>,
    context: local::RequestContext,
    request_id: String,
    request_handle: String,
    authorize: bool,
    yes: bool,
) -> anyhow::Result<RequestCommandOutcome> {
    let target = api_target(&context, &request_id);
    let current = get_request_auto_merge(api, target)?;
    let (command, response, action) = if authorize {
        let revision_id = current.revision_id.clone().ok_or_else(|| {
            anyhow::anyhow!(
                "Scope did not identify a current revision for request {request_handle}"
            )
        })?;
        let head_oid = current.head_oid.ok_or_else(|| {
            anyhow::anyhow!("Scope did not identify a current head for request {request_handle}")
        })?;
        require_confirmation(
            &format!(
                "Enable auto-merge for request {request_handle} at revision {}. If CI needs permission, run scope request ci --approve separately",
                short_oid(head_oid.as_str())
            ),
            yes,
        )?;
        (
            "request.merge.auto",
            authorize_request_auto_merge(api, target, revision_id, head_oid)?,
            "Auto-merge enabled",
        )
    } else {
        let intent_id = current
            .intent
            .map(|intent| intent.id)
            .ok_or_else(|| crate::error::CliError::conflict("auto-merge is not active"))?;
        require_confirmation(
            &format!("Cancel auto-merge for request {request_handle}"),
            yes,
        )?;
        (
            "request.merge.cancel-auto",
            cancel_request_auto_merge(api, target, intent_id)?,
            "Automatic merge authorization canceled",
        )
    };
    let human_lines = auto_merge_receipt_lines(action, &response);
    Ok(RequestCommandOutcome::new(
        command,
        RepoResponse {
            repo: context.repo,
            response,
        },
        human_lines,
    ))
}

pub(super) fn rate_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
    score: u8,
    reason: String,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let response = rate_request(api, api_target(&context, &request_id), score, reason)?;
    let human_line = format!(
        "Rated @{} {}/5 — {}",
        terminal_text(&response.subject.handle),
        response.score,
        terminal_text(&response.reason)
    );
    Ok(RequestCommandOutcome::new(
        "request.rate",
        TargetResponse {
            repo: context.repo,
            request_id,
            response,
        },
        vec![human_line],
    ))
}

fn events_through_version(
    events: Vec<crate::api::RequestEventResponse>,
    version: u64,
) -> Vec<crate::api::RequestEventResponse> {
    events
        .into_iter()
        .filter(|event| event.position <= version)
        .collect()
}

pub(super) fn full_request_activity(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    after_position: u64,
    version: u64,
) -> anyhow::Result<crate::api::RequestActivityPageResponse> {
    let mut events = Vec::new();
    let mut after = after_position;
    while after < version {
        let page = get_request_activity(api, target, after, 100)?;
        let page_events = events_through_version(page.events, version);
        let next = page_events
            .last()
            .map(|event| event.position)
            .unwrap_or(after);
        events.extend(page_events);
        if next == after {
            break;
        }
        after = next;
    }
    Ok(crate::api::RequestActivityPageResponse {
        events,
        through_position: version,
    })
}

pub(super) fn check_imports(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> RepositoryRequestDependencyDiffResponse {
    crate::api::request_dependencies(api, target).unwrap_or_else(|error| {
        RepositoryRequestDependencyDiffResponse {
            status: RepositoryDependencyCheckStatus::Failed,
            diff: None,
            error: Some(format!("{error:#}")),
        }
    })
}

pub(super) fn show_one_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let context = load_context(git_repo, api, target.remote.as_deref())?;
    let request_id = request_id_for_context(api, &context, target.request)?;
    let crate::api::RequestStateResponse {
        detail,
        checks,
        auto_merge,
        viewer: _,
    } = crate::api::get_request_state(api, api_target(&context, &request_id))?;
    let reads_imports = || {
        anyhow::Ok(
            detail.request.change.is_some()
                && detail.request.permissions.can_read_change
                && crate::repository_views::reads_full_view(&context.repo)?,
        )
    };
    if reads_imports().unwrap_or(false) {
        crate::api::ask_dependencies_early(api, api_target(&context, &request_id));
    }
    let activity = full_request_activity(
        api,
        api_target(&context, &request_id),
        0,
        detail.request.activity_version,
    )?;
    let reads_imports = reads_imports()?;
    let mut human_lines = request_detail_lines(&detail, &context.views);
    human_lines.extend(super::render::review_bots_detail_lines(&checks));
    human_lines.extend(auto_merge_status_lines(&auto_merge));
    human_lines.extend(request_activity_lines_for_response(&activity));
    let dependencies = if reads_imports {
        crate::execution::emit_human_lines(std::mem::take(&mut human_lines))?;
        let mut progress = crate::progress::PreparationProgress::start("Checking imports…")?;
        let dependencies = check_imports(api, api_target(&context, &request_id));
        progress.finish()?;
        human_lines = super::render::import_change_lines(&dependencies, &context.views);
        Some(dependencies)
    } else {
        None
    };
    Ok(RequestCommandOutcome::new(
        "request.show",
        DetailResult {
            repo: context.repo,
            detail,
            activity: Some(activity),
            auto_merge: Some(auto_merge),
            review_bots: Some(checks.review_bots),
            dependencies,
        },
        human_lines,
    ))
}
