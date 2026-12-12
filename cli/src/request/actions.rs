use super::*;
use crate::api::ApiSession;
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
    let (context, request_id) = load_context_and_request_id(git_repo, api, target)?;
    let detail = context.request(api, &request_id).detail()?;
    Ok((context, request_id, detail))
}

pub(super) fn ask_for_change(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestAskArgs,
) -> anyhow::Result<()> {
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
    emit_response("request.ask", context.repo, response, human_lines)
}

pub(super) fn submit_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
    yes: bool,
) -> anyhow::Result<()> {
    let (context, request_id, before) = load_exact_request(git_repo, api, target)?;
    require_confirmation("Submit this request to its maintainers", yes)?;
    let target = context.request(api, &request_id);
    let response = target.submit().or_else(|error| {
        if !matches!(
            crate::error::response(&error).code,
            ErrorCode::ServiceUnavailable | ErrorCode::RequestTimeout
        ) {
            return Err(error);
        }
        confirmed_submission(target, &before.request).ok_or(error)
    })?;
    let mut human_lines = request_mutation_receipt_lines("Submitted", &response);
    if !crate::execution::json() {
        match target.checks() {
            Ok(checks) => human_lines.extend(super::render::github_delivery_lines(&checks)),
            Err(error) => human_lines.push(format!(
                "Could not confirm GitHub delivery. Run `scope request ci --request {}`.\n{}",
                terminal_text(&request_id),
                terminal_text(&error.to_string())
            )),
        }
    }
    emit_response("request.submit", context.repo, response, human_lines)
}

fn confirmed_submission(
    target: RequestTarget<'_>,
    before: &crate::api::RequestSummaryResponse,
) -> Option<crate::api::RequestMutationResponse> {
    if !before.permissions.can_submit || before.submitted_at_unix.is_some() {
        return None;
    }
    let head = &before.change.as_ref()?.head_oid;
    let request = target.detail().ok()?.request;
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
) -> anyhow::Result<()> {
    let (context, request_id) = load_context_and_request_id(git_repo, api, target)?;
    let response = context.request(api, &request_id).reopen()?;
    let human_lines = request_mutation_receipt_lines("Reopened", &response);
    emit_response("request.reopen", context.repo, response, human_lines)
}

pub(super) fn edit_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestEditArgs,
) -> anyhow::Result<()> {
    let supplied_description = args.description_file.map(text::read_markdown).transpose()?;
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let target = context.request(api, &request_id);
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
            target,
            &before,
            args.title,
            supplied_description,
            args.attachments,
        )?;
        if edits_links {
            let retry = links_retry_command(target, &links);
            let linked = target
                .edit_links(links)
                .map_err(|error| links_not_saved(&request_id, retry, error))?;
            human_lines.extend(render::links_lines(&linked));
        }
        (response, attachments, human_lines)
    } else {
        let linked = target.edit_links(links)?;
        let link_lines = render::links_lines(&linked);
        let response = crate::api::RequestMutationResponse {
            request: linked.request,
        };
        let mut human_lines = request_mutation_receipt_lines("Edited request", &response);
        human_lines.extend(link_lines);
        (response, Vec::new(), human_lines)
    };
    emit(
        "request.edit",
        &MutationResult {
            repo: context.repo,
            response,
            attachments,
        },
        human_lines,
    )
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
    target: RequestTarget<'_>,
    before: &crate::api::RequestDetailResponse,
    title: Option<String>,
    supplied_description: Option<String>,
    attachments: args::RequestAttachmentArgs,
) -> anyhow::Result<IdentityEdit> {
    let has_attachments = !attachments.paths.is_empty();
    let uploaded = attachments::upload(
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
    let response = target.edit_identity(crate::api::EditRequestIdentityRequest {
        title,
        description_markdown: description,
        expected_description_markdown: has_attachments
            .then(|| before.request.description_markdown.clone()),
    })?;
    let mut human_lines = request_mutation_receipt_lines("Edited request", &response);
    human_lines.extend(attachment_receipt_lines(&uploaded.attachments));
    let attachments = uploaded.complete_saved(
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
) -> anyhow::Result<()> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let handle = exact_handle(handle)?;
    let (command, response, human_line) = if invite {
        let response = context.request(api, &request_id).invite(handle)?;
        let human_line = invitee_added_receipt(&response);
        ("request.invite", response, human_line)
    } else {
        let response = context.request(api, &request_id).uninvite(handle)?;
        let human_line = invitee_removed_receipt(&response);
        ("request.uninvite", response, human_line)
    };
    emit_response(command, context.repo, response, vec![human_line])
}

pub(super) fn leave_invited_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<()> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let response = context.request(api, &request_id).leave()?;
    let human_line = leave_receipt(&request_id, &response);
    emit_target(
        "request.leave",
        context.repo,
        request_id,
        response,
        human_line,
    )
}

pub(super) fn merge_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestMergeArgs,
) -> anyhow::Result<()> {
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let head_oid = change::request_change(&before.request)?.head_oid.clone();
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
    require_confirmation(
        &format!("Merge request {} into main", before.request.handle),
        args.yes,
    )?;
    let response = context.request(api, &request_id).merge(head_oid)?;
    let human_lines = request_mutation_receipt_lines("Merged", &response);
    emit_response("request.merge", context.repo, response, human_lines)
}

fn update_request_auto_merge(
    api: ApiSession<'_>,
    context: local::RequestContext,
    request_id: String,
    request_handle: String,
    authorize: bool,
    yes: bool,
) -> anyhow::Result<()> {
    let target = context.request(api, &request_id);
    let current = target.auto_merge()?;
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
            target.authorize_auto_merge(revision_id, head_oid)?,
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
            target.cancel_auto_merge(intent_id)?,
            "Automatic merge authorization canceled",
        )
    };
    let human_lines = auto_merge_receipt_lines(action, &response);
    emit_response(command, context.repo, response, human_lines)
}

pub(super) fn rate_request_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
    score: u8,
    reason: String,
) -> anyhow::Result<()> {
    let (context, request_id, _) = load_exact_request(git_repo, api, target)?;
    let response = context.request(api, &request_id).rate(score, reason)?;
    let human_line = format!(
        "Rated @{} {}/5 — {}",
        terminal_text(&response.subject.handle),
        response.score,
        terminal_text(&response.reason)
    );
    emit_target(
        "request.rate",
        context.repo,
        request_id,
        response,
        human_line,
    )
}

pub(super) fn full_request_activity(
    target: RequestTarget<'_>,
    after_position: u64,
    version: u64,
) -> anyhow::Result<crate::api::RequestActivityPageResponse> {
    let mut events = Vec::new();
    let mut after = after_position;
    while after < version {
        let page = target.activity(after)?;
        events.extend(
            page.events
                .into_iter()
                .filter(|event| event.position <= version),
        );
        let next = events.last().map_or(after, |event| event.position);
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

pub(super) fn show_one_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    target: RequestTargetArgs,
) -> anyhow::Result<()> {
    let (context, request_id, detail) = load_exact_request(git_repo, api, target)?;
    let target = context.request(api, &request_id);
    let activity = full_request_activity(target, 0, detail.request.activity_version)?;
    let auto_merge = target.auto_merge()?;
    let checks = target.checks()?;
    let mut human_lines = request_detail_lines(&detail, &context.views);
    human_lines.extend(super::render::review_bots_detail_lines(&checks));
    human_lines.extend(auto_merge_status_lines(&auto_merge));
    human_lines.extend(request_activity_lines_for_response(&activity));
    emit(
        "request.show",
        &DetailResult {
            repo: context.repo,
            detail,
            activity: Some(activity),
            auto_merge: Some(auto_merge),
            review_bots: Some(checks.review_bots),
        },
        human_lines,
    )
}
