use crate::api::{
    LeaveRequestResponse, RepoSummaryResponse, RepositoryActor, RequestActivityPageResponse,
    RequestCloseResponse, RequestDiscussionMutationResponse,
    RequestDiscussionReplyMutationResponse, RequestEventPayload, RequestInviteeMutationResponse,
    RequestMergeabilityResponse, RequestMergeabilityStatus, RequestMutationResponse,
    RequestPermissionsResponse, RequestState, RequestSummaryResponse, ViewId,
};
use crate::display::{short_oid, terminal_text};
use scope_api_contract::{
    RequestAskOriginResponse, RequestAskerResponse, RequestDetailResponse,
    RequestResolutionRollupResponse,
};
use scope_api_contract::{
    RequestDiffSide, RequestDiscussionAuthorResponse, RequestDiscussionLatestPosition,
    RequestDiscussionSummaryResponse,
};
use scope_domain::views::Views;

mod auto_merge;
mod checks;
mod conflicts;
mod discussions;
mod imports;
mod links;
mod navigation;
mod review_bots;
use auto_merge::activity_line as auto_merge_activity_line;
pub(super) use auto_merge::{
    receipt_lines as auto_merge_receipt_lines, status_lines as auto_merge_status_lines,
};
pub(super) use checks::{github_delivery_lines, request_checks_lines};
pub(super) use conflicts::{conflict_lines, conflict_refusal};
pub(super) use discussions::list_lines as discussion_list_lines;
pub(super) use imports::import_change_lines;
pub(super) use links::links_lines;
pub(super) use navigation::parent_label;
pub(super) use review_bots::detail_lines as review_bots_detail_lines;

pub(super) fn repo_access_lines(repo: &RepoSummaryResponse) -> Vec<String> {
    vec![
        format!("Scope repo: {}/{}", repo.owner_handle, repo.name),
        format!("Permission: {}", access_label(repo.access.actor)),
    ]
}

pub(super) fn request_activity_lines_for_response(
    activity: &RequestActivityPageResponse,
) -> Vec<String> {
    let lines = request_activity_lines(activity);
    if lines.is_empty() {
        return Vec::new();
    }
    let mut rendered = vec!["Activity:".to_string()];
    for line in lines {
        rendered.push(format!("  {line}"));
    }
    rendered
}

pub(super) fn request_mutation_receipt_lines(
    action: &str,
    response: &RequestMutationResponse,
) -> Vec<String> {
    let action = terminal_text(action);
    vec![format!("{action} · {}", request_line(&response.request))]
}

pub(super) fn invitee_added_receipt(response: &RequestInviteeMutationResponse) -> String {
    format!(
        "Invited @{} · can now push request {}",
        terminal_text(&response.invitee.user.handle),
        terminal_text(&response.request.handle)
    )
}

pub(super) fn invitee_removed_receipt(response: &RequestInviteeMutationResponse) -> String {
    format!(
        "Removed @{} from request {}",
        terminal_text(&response.invitee.user.handle),
        terminal_text(&response.request.handle)
    )
}

pub(super) fn leave_receipt(request_id: &str, response: &LeaveRequestResponse) -> String {
    format!(
        "@{} left request {}",
        terminal_text(&response.invitee.user.handle),
        request_id
    )
}

pub(super) fn close_receipt(request_id: &str, response: &RequestCloseResponse) -> String {
    if response.deleted {
        format!("Closed and removed draft request {request_id}")
    } else if let Some(request) = response.request.as_ref() {
        format!(
            "Closed request {} · remains in history",
            terminal_text(&request.handle)
        )
    } else {
        format!("Closed request {request_id}")
    }
}

pub(super) fn discussion_started_receipt(
    request_id: &str,
    response: &RequestDiscussionMutationResponse,
) -> Vec<String> {
    let discussion = &response.discussion;
    let mut lines = vec![format!(
        "Created discussion {} on request {}",
        terminal_text(&discussion.id),
        terminal_text(request_id),
    )];
    if let Some(anchor) = discussion.anchor.as_ref() {
        let mut reference = format!("Revision {}", terminal_text(&anchor.revision_id));
        if let Some(commit) = anchor.commit_oid.as_deref() {
            reference.push_str(&format!(" · commit {}", short_oid(commit)));
        }
        if let Some(path) = anchor.path.as_deref() {
            reference.push_str(&format!(" · {}", terminal_text(path)));
            if let Some(lines) = anchor.lines.as_ref() {
                reference.push_str(&format!(
                    ":{} ({})",
                    line_span(lines.start_line, lines.end_line),
                    diff_side_label(lines.side)
                ));
            }
        }
        match anchor.latest.as_ref() {
            Some(RequestDiscussionLatestPosition::Mapped {
                revision_id,
                start_line,
                end_line,
            }) => reference.push_str(&format!(
                " · latest revision {}: {}",
                terminal_text(revision_id),
                line_span(*start_line, *end_line)
            )),
            Some(RequestDiscussionLatestPosition::Outdated { revision_id }) => {
                reference.push_str(&format!(
                    " · outdated on latest revision {}",
                    terminal_text(revision_id)
                ))
            }
            None => {}
        }
        lines.push(reference);
    }
    lines
}

fn line_span(start_line: u32, end_line: u32) -> String {
    if start_line == end_line {
        start_line.to_string()
    } else {
        format!("{start_line}-{end_line}")
    }
}

fn diff_side_label(side: RequestDiffSide) -> &'static str {
    match side {
        RequestDiffSide::Old => "old",
        RequestDiffSide::New => "new",
    }
}

pub(super) fn discussion_replied_receipt(
    response: &RequestDiscussionReplyMutationResponse,
) -> String {
    format!(
        "Replied to discussion {}{} · reply {}",
        terminal_text(&response.discussion.id),
        github_origin(&response.discussion),
        terminal_text(&response.reply.id),
    )
}

pub(super) fn discussion_resolved_receipt(response: &RequestDiscussionMutationResponse) -> String {
    format!(
        "Resolved discussion {}{}",
        terminal_text(&response.discussion.id),
        github_origin(&response.discussion),
    )
}

pub(super) fn discussion_reopened_receipt(
    response: &RequestDiscussionReplyMutationResponse,
) -> String {
    format!(
        "Reopened discussion {}{} · reply {}",
        terminal_text(&response.discussion.id),
        github_origin(&response.discussion),
        terminal_text(&response.reply.id),
    )
}

fn github_origin(discussion: &RequestDiscussionSummaryResponse) -> String {
    match &discussion.author {
        Some(RequestDiscussionAuthorResponse::GitHub {
            account,
            source_url,
        }) => format!(
            " from {} via GitHub ({})",
            terminal_text(&account.login),
            terminal_text(source_url)
        ),
        _ => String::new(),
    }
}

pub(super) fn request_line(request: &RequestSummaryResponse) -> String {
    let mut line = format!(
        "{:<9}  {} ({}) — {}",
        state_label(request.state),
        terminal_text(&request.handle),
        terminal_text(&request.id),
        terminal_text(&request.title),
    );
    if let Some(change) = &request.change {
        line.push_str(&format!(" · head {}", short_oid(&change.head_oid)));
    }
    line
}

pub(super) fn wait_label(submitted_at_unix: u64, now_unix: u64) -> String {
    let seconds = now_unix.saturating_sub(submitted_at_unix);
    if seconds < 60 {
        "<1m".to_string()
    } else if seconds < 60 * 60 {
        format!("{}m", seconds / 60)
    } else if seconds < 24 * 60 * 60 {
        format!("{}h", seconds / (60 * 60))
    } else {
        format!("{}d", seconds / (24 * 60 * 60))
    }
}

pub(super) fn request_detail_lines(detail: &RequestDetailResponse, views: &Views) -> Vec<String> {
    let request = &detail.request;
    let mut lines = vec![
        request_line(request),
        format!(
            "  lifecycle: {} · {}",
            state_label(request.state),
            if request.submitted_at_unix.is_some() {
                "submitted"
            } else {
                "not yet submitted"
            }
        ),
    ];
    lines.extend(ask_lines(detail));
    match &request.change {
        Some(change) => {
            lines.push(format!(
                "  branch: {} · base {} {} · head {}",
                terminal_text(&change.branch_name),
                view_label(views, &request.view),
                short_oid(&change.main_ancestor_oid),
                short_oid(&change.head_oid)
            ));
            lines.extend(
                detail
                    .diff_stat
                    .as_ref()
                    .map(super::line_counts::detail_line),
            );
            lines.push(format!(
                "  stack: depth {} · {:?}",
                change.stack_depth, change.stack_status
            ));
            lines.extend(navigation::lines(
                &request.handle,
                change,
                &detail.stack_navigation,
            ));
        }
        None => lines.push(format!(
            "  change: none yet · {} view · start one with `{}`",
            view_name(views, &request.view),
            super::change::start_for_command(request)
        )),
    }
    if !request.description_markdown.trim().is_empty() {
        lines.push(format!(
            "  description: {}",
            terminal_text(request.description_markdown.trim())
        ));
    }
    lines.push(if request.invitees.is_empty() {
        "  invitees: none".to_string()
    } else {
        format!(
            "  invitees: {}",
            request
                .invitees
                .iter()
                .map(|invitee| format!("@{}", terminal_text(&invitee.user.handle)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    lines.extend(links_lines(detail));
    lines.extend(resolution_line(detail.resolution_rollup));
    lines.push(format!(
        "  capabilities: {}",
        capabilities_label(&request.permissions)
    ));
    lines.push(format!(
        "  mergeability: {}",
        mergeability_label(&request.mergeability)
    ));
    lines.extend(
        conflict_lines(
            &request.mergeability,
            &request.id,
            request.permissions.can_push_branch,
        )
        .into_iter()
        .map(|line| format!("  {line}")),
    );
    if let Some(merged_at) = request.merged_at_unix {
        lines.push(format!(
            "  merge: {} → {} · at {merged_at}",
            request
                .merged_head_oid
                .as_deref()
                .or(request
                    .change
                    .as_ref()
                    .map(|change| change.head_oid.as_str()))
                .map(short_oid)
                .unwrap_or("unknown"),
            request
                .merged_main_oid
                .as_deref()
                .map(short_oid)
                .unwrap_or("unknown")
        ));
    }
    lines
}

fn ask_lines(detail: &RequestDetailResponse) -> Vec<String> {
    let Some(ask) = &detail.request.ask else {
        return Vec::new();
    };
    let mut line = format!("  ask: {}", terminal_text(&ask.handle));
    if let RequestAskOriginResponse::GitHubIssue {
        github_issue_number,
        source_url,
    } = &ask.origin
    {
        line.push_str(&format!(
            " · GitHub issue #{github_issue_number} ({})",
            terminal_text(source_url)
        ));
    }
    match &detail.asker {
        Some(RequestAskerResponse::User { user }) => {
            line.push_str(&format!(" · asked by @{}", terminal_text(&user.handle)));
        }
        Some(RequestAskerResponse::GitHub { account }) => {
            line.push_str(&format!(
                " · asked by {} on GitHub",
                terminal_text(&account.login)
            ));
        }
        None => {}
    }
    let mut lines = vec![line];
    if !ask.text_markdown.trim().is_empty() {
        lines.push(format!(
            "  ask text: {}",
            terminal_text(ask.text_markdown.trim())
        ));
    }
    lines
}

fn resolution_line(rollup: RequestResolutionRollupResponse) -> Option<String> {
    if rollup.total == 0 {
        return None;
    }
    let mut line = format!(
        "  resolution: {} of {} resolving requests merged",
        rollup.merged, rollup.total
    );
    if rollup.open > 0 {
        line.push_str(&format!(" · {} open", rollup.open));
    }
    Some(line)
}

fn landed_activity_line(action: &str, head_oid: &str, main_oid: Option<&str>) -> String {
    let mut line = format!("{action} · head {}", short_oid(head_oid));
    if let Some(main_oid) = main_oid {
        line.push_str(&format!(" · main {}", short_oid(main_oid)));
    }
    line
}

fn request_activity_lines(activity: &RequestActivityPageResponse) -> Vec<String> {
    let mut events = activity.events.iter().collect::<Vec<_>>();
    events.sort_by_key(|event| event.position);
    let mut lines = Vec::new();
    for event in events {
        let action = match &event.payload {
            RequestEventPayload::BaseRetargeted {
                landed_head_oid,
                main_oid,
                ..
            } => landed_activity_line("Parent landed", landed_head_oid, main_oid.as_deref()),
            RequestEventPayload::Started { .. } => "Started request".to_string(),
            RequestEventPayload::Submitted { head_oid } => {
                format!("Submitted · head {}", short_oid(head_oid))
            }
            RequestEventPayload::RevisionPushed {
                old_head_oid,
                new_head_oid,
                note,
            } => {
                let mut line = format!(
                    "Revision pushed · {}..{}",
                    short_oid(old_head_oid),
                    short_oid(new_head_oid)
                );
                if let Some(note) = note {
                    line.push_str(&format!(" · {}", terminal_text(note)));
                }
                line
            }
            RequestEventPayload::Merged { head_oid, main_oid } => {
                landed_activity_line("Merged", head_oid, main_oid.as_deref())
            }
            RequestEventPayload::Closed { head_oid } => match head_oid {
                Some(head_oid) => format!("Closed · head {}", short_oid(head_oid)),
                None => "Closed".to_string(),
            },
            RequestEventPayload::Reopened { head_oid } => match head_oid {
                Some(head_oid) => format!("Reopened · head {}", short_oid(head_oid)),
                None => "Reopened".to_string(),
            },
            RequestEventPayload::IdentityEdited { .. } => "Edited title or description".to_string(),
            RequestEventPayload::WorkStarted {} => "Started working on it".to_string(),
            RequestEventPayload::WorkReleased {} => "Released it".to_string(),
            RequestEventPayload::ChangeAttached { branch_name } => {
                format!("Added branch {}", terminal_text(branch_name))
            }
            RequestEventPayload::DiscussionResolved { discussion_id } => {
                format!("Resolved discussion {}", terminal_text(discussion_id))
            }
            RequestEventPayload::DiscussionReopened { discussion_id } => {
                format!("Reopened discussion {}", terminal_text(discussion_id))
            }
            payload @ (RequestEventPayload::AutoMergeEnabled { .. }
            | RequestEventPayload::AutoMergeCancelled { .. }
            | RequestEventPayload::AutoMergeStopped { .. }
            | RequestEventPayload::AutoMergeFulfilled { .. }) => auto_merge_activity_line(payload),
        };
        lines.push(format!("{action} · at {}", event.created_at_unix));
    }
    lines
}

fn capabilities_label(permissions: &RequestPermissionsResponse) -> String {
    let capabilities = [
        (permissions.can_push_branch, "push"),
        (permissions.can_pull_branch, "pull"),
        (permissions.can_submit, "submit"),
        (permissions.can_edit_identity, "edit"),
        (permissions.can_manage_invitees, "invitees"),
        (permissions.can_leave_request, "leave"),
        (permissions.can_merge, "merge"),
        (permissions.can_close, "close"),
        (permissions.can_reopen, "reopen"),
        (permissions.can_open_discussion, "discuss"),
        (permissions.can_reply_to_discussion, "reply"),
    ]
    .into_iter()
    .filter_map(|(allowed, label)| allowed.then_some(label))
    .collect::<Vec<_>>();
    if capabilities.is_empty() {
        "view only".to_string()
    } else {
        capabilities.join(", ")
    }
}

pub(super) fn mergeability_label(mergeability: &RequestMergeabilityResponse) -> String {
    match mergeability.status {
        RequestMergeabilityStatus::Ready => "ready".to_string(),
        RequestMergeabilityStatus::Closed => "closed".to_string(),
        RequestMergeabilityStatus::Merged => "merged".to_string(),
        RequestMergeabilityStatus::Draft => "draft".to_string(),
        RequestMergeabilityStatus::NoChangeYet => "no change yet".to_string(),
        RequestMergeabilityStatus::RepositoryNotReady => "repository not ready".to_string(),
        RequestMergeabilityStatus::NotMaintainer => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "repo maintainer required".to_string()),
        RequestMergeabilityStatus::MissingRequestBranch => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "request branch has not been pushed".to_string()),
        RequestMergeabilityStatus::NeedsMainUpdate => {
            "request view main moved; restack onto main".to_string()
        }
        RequestMergeabilityStatus::IntegrationConflict => conflicts::label(mergeability),
        RequestMergeabilityStatus::ConflictsNotChecked => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "not checked for conflicts with main yet".to_string()),
        RequestMergeabilityStatus::WaitingForParent
        | RequestMergeabilityStatus::ParentRewritten
        | RequestMergeabilityStatus::ParentClosed
        | RequestMergeabilityStatus::AncestorBlocked => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "request dependency blocks merge".to_string()),
        RequestMergeabilityStatus::ChecksNotEvaluated
        | RequestMergeabilityStatus::ChecksAwaitingApproval
        | RequestMergeabilityStatus::ChecksPending
        | RequestMergeabilityStatus::ChecksFailed
        | RequestMergeabilityStatus::ChecksConfigurationError => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "CI has not passed".to_string()),
        RequestMergeabilityStatus::ReviewsPending
        | RequestMergeabilityStatus::ReviewFindingsOpen => mergeability
            .reason
            .clone()
            .unwrap_or_else(|| "review bots have not cleared".to_string()),
    }
}

fn access_label(actor: RepositoryActor) -> &'static str {
    match actor {
        RepositoryActor::Owner => "owner",
        RepositoryActor::Member => "member",
        RepositoryActor::Public => "public contributor",
    }
}

pub(super) fn view_label(views: &Views, view: &ViewId) -> String {
    format!("{} main", view_name(views, view))
}

pub(super) fn view_name(views: &Views, view: &ViewId) -> String {
    terminal_text(views.display_name(&view.clone().into()))
}

fn state_label(state: RequestState) -> &'static str {
    match state {
        RequestState::Asked => "asked",
        RequestState::Draft => "draft",
        RequestState::Open => "open",
        RequestState::Closed => "closed",
        RequestState::Merged => "merged",
    }
}
