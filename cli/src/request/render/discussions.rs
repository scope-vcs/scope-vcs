use super::{diff_side_label, line_span};
use crate::display::terminal_text;
use scope_api_contract::{
    RequestDiscussionAnchor, RequestDiscussionAuthorResponse, RequestDiscussionStatus,
    RequestDiscussionSummaryResponse,
};

pub(in crate::request) fn list_lines(
    discussions: &[RequestDiscussionSummaryResponse],
) -> Vec<String> {
    if discussions.is_empty() {
        return vec!["No discussions.".to_string()];
    }
    discussions.iter().map(list_line).collect()
}

fn list_line(discussion: &RequestDiscussionSummaryResponse) -> String {
    let replies = match discussion.reply_count {
        1 => "1 reply".to_string(),
        count => format!("{count} replies"),
    };
    let first_line = discussion.body_markdown.lines().next().unwrap_or_default();
    format!(
        "{} · {} · {} · {} · {replies} · {}",
        terminal_text(&discussion.id),
        status_label(discussion.status),
        author_label(discussion.author.as_ref()),
        anchor_label(discussion.anchor.as_ref()),
        terminal_text(first_line),
    )
}

fn status_label(status: RequestDiscussionStatus) -> &'static str {
    match status {
        RequestDiscussionStatus::Open => "open",
        RequestDiscussionStatus::Resolved => "resolved",
    }
}

fn author_label(author: Option<&RequestDiscussionAuthorResponse>) -> String {
    match author {
        Some(RequestDiscussionAuthorResponse::User { handle, .. }) => {
            format!("@{}", terminal_text(handle))
        }
        Some(RequestDiscussionAuthorResponse::GitHub { account, .. }) => {
            format!("{} via GitHub", terminal_text(&account.login))
        }
        None => "deleted user".to_string(),
    }
}

fn anchor_label(anchor: Option<&RequestDiscussionAnchor>) -> String {
    let Some(anchor) = anchor else {
        return "request".to_string();
    };
    let Some(path) = anchor.path.as_deref() else {
        return format!("revision {}", terminal_text(&anchor.revision_id));
    };
    match anchor.lines.as_ref() {
        Some(lines) => format!(
            "{}:{} ({})",
            terminal_text(path),
            line_span(lines.start_line, lines.end_line),
            diff_side_label(lines.side)
        ),
        None => terminal_text(path),
    }
}
