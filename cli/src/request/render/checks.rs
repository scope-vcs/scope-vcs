use super::{conflict_lines, mergeability_label, review_bots};
use crate::api::{
    GitHubCheckConclusion, GitHubCheckStatus, RequestCheckEvaluationState, RequestCheckResponse,
    RequestChecksOutcome, RequestChecksResponse, RequestGitHubPullRequestResponse,
    RequestGitHubPullRequestState, RequestGitHubPushResponse, RequestGitHubPushState,
};
use crate::display::{short_oid, terminal_text};

pub(in crate::request) fn request_checks_lines(
    checks: &RequestChecksResponse,
    can_push: bool,
) -> Vec<String> {
    let mut lines = vec![
        match &checks.head_oid {
            Some(head_oid) => format!(
                "Request {}, head {}",
                terminal_text(&checks.request_id),
                short_oid(head_oid.as_str())
            ),
            None => format!("Request {}", terminal_text(&checks.request_id)),
        },
        format!("CI: {}", checks_outcome_label(checks)),
    ];
    if let Some(message) = &checks.message {
        lines.push(format!("  {}", terminal_text(message)));
    }
    if checks.state == Some(RequestCheckEvaluationState::NoChecks) {
        lines.push("  No CI is required for this revision.".to_string());
    }
    for check in &checks.checks {
        lines.push(check_line(check));
    }
    if let Some(push) = &checks.github_push {
        lines.push(github_push_line(push));
    }
    if let Some(pull_request) = &checks.github_pull_request {
        lines.push(github_pull_request_line(pull_request));
    }
    lines.extend(review_bots::checks_lines(checks));
    if checks.private_request_on_public_github {
        lines.push(
            "GitHub: CI runs in a public GitHub repository, so this request is public there."
                .to_string(),
        );
    }
    lines.push(format!(
        "Mergeability: {}",
        mergeability_label(&checks.mergeability)
    ));
    lines.extend(conflict_lines(
        &checks.mergeability,
        &checks.request_id,
        can_push,
    ));
    if checks.can_approve
        && let Some(head_oid) = &checks.head_oid
    {
        if checks.changes_github_workflows {
            lines.push(
                "This request changes GitHub workflow files. Approving runs them with your repository's secrets."
                    .to_string(),
            );
        }
        if checks.changes_build_scripts {
            lines
                .push("This request changes build or install scripts that CI may run.".to_string());
        }
        let command = format!("`scope request ci --approve --head {}`", head_oid.as_str());
        lines.push(if checks.github_push.is_some() {
            format!("Send this revision to GitHub Actions with {command}.")
        } else {
            format!("Allow CI for this revision with {command}.")
        });
    }
    lines
}

pub(in crate::request) fn github_delivery_lines(checks: &RequestChecksResponse) -> Vec<String> {
    let Some(push) = &checks.github_push else {
        return Vec::new();
    };
    let watch = "Watch it with `scope request ci`.";
    let head = checks
        .head_oid
        .as_ref()
        .map_or("unknown", |head_oid| short_oid(head_oid.as_str()));
    let branch = terminal_text(&push.branch);
    let queued = match (push.state, push.error.as_deref().map(terminal_text)) {
        (RequestGitHubPushState::Sending, None) => {
            format!("GitHub: head {head} is queued for {branch}; its checks start once it arrives.")
        }
        (RequestGitHubPushState::Sending, Some(error)) => format!(
            "GitHub: head {head} is queued for {branch}; its checks start once it arrives. The last attempt failed: {error}"
        ),
        (RequestGitHubPushState::AwaitingApproval, _) => format!(
            "GitHub: head {head} waits for maintainer approval before going to {branch}; its checks start once it arrives."
        ),
        _ => github_push_line(push),
    };
    vec![queued, watch.to_string()]
}

fn github_push_line(push: &RequestGitHubPushResponse) -> String {
    let branch = terminal_text(&push.branch);
    let error = push.error.as_deref().map(terminal_text);
    match (push.state, error) {
        (RequestGitHubPushState::AwaitingApproval, _) => {
            format!("GitHub: waits for approval before going to {branch}")
        }
        (RequestGitHubPushState::Sending, None) => format!("GitHub: sending to {branch}"),
        (RequestGitHubPushState::Sending, Some(error)) => {
            format!("GitHub: sending to {branch} again; the last attempt failed: {error}")
        }
        (RequestGitHubPushState::Sent, _) => format!("GitHub: sent to {branch}"),
        (RequestGitHubPushState::Failed, None) => format!("GitHub: sending to {branch} failed"),
        (RequestGitHubPushState::Failed, Some(error)) => {
            format!("GitHub: sending to {branch} failed: {error}")
        }
    }
}

fn github_pull_request_line(pull_request: &RequestGitHubPullRequestResponse) -> String {
    let named = match (pull_request.number, pull_request.url.as_deref()) {
        (Some(number), Some(url)) => format!("pull request #{number} ({})", terminal_text(url)),
        _ => "pull request".to_string(),
    };
    let error = pull_request.error.as_deref().map(terminal_text);
    match (pull_request.state, error) {
        (RequestGitHubPullRequestState::Opening, None) => format!("GitHub: opening a {named}"),
        (RequestGitHubPullRequestState::Opening, Some(error)) => {
            format!("GitHub: opening a {named} again; the last attempt failed: {error}")
        }
        (RequestGitHubPullRequestState::Open, _) => format!("GitHub: {named} for review bots"),
        (RequestGitHubPullRequestState::Closed, _) => format!("GitHub: {named} closed"),
        (RequestGitHubPullRequestState::ClosedOnGitHub, _) => {
            format!("GitHub: {named} was closed on GitHub")
        }
        (RequestGitHubPullRequestState::Merged, _) => {
            format!("GitHub: {named} was merged on GitHub")
        }
        (RequestGitHubPullRequestState::Failed, None) => {
            format!("GitHub: keeping the {named} in step failed")
        }
        (RequestGitHubPullRequestState::Failed, Some(error)) => {
            format!("GitHub: keeping the {named} in step failed: {error}")
        }
    }
}

fn checks_outcome_label(checks: &RequestChecksResponse) -> &'static str {
    match checks.outcome {
        RequestChecksOutcome::NotEvaluated => "not evaluated for this commit yet",
        RequestChecksOutcome::AwaitingApproval => "waiting for maintainer approval",
        RequestChecksOutcome::ConfigurationError => "configuration error",
        RequestChecksOutcome::Clear
            if checks.state == Some(RequestCheckEvaluationState::NoChecks) =>
        {
            "not required"
        }
        RequestChecksOutcome::Clear => "passed",
        RequestChecksOutcome::Failed => "failed",
        RequestChecksOutcome::Pending => match checks.github_push.as_ref().map(|push| push.state) {
            Some(RequestGitHubPushState::Failed) => "couldn't start",
            Some(RequestGitHubPushState::Sending) => "starting",
            _ => "running",
        },
    }
}

fn check_line(check: &RequestCheckResponse) -> String {
    let state = match (check.status, check.conclusion) {
        (None, _) => "no run yet",
        (Some(_), Some(conclusion)) => github_conclusion_label(conclusion),
        (Some(status), None) => github_status_label(status),
    };
    match &check.details_url {
        Some(url) => format!(
            "  {} · GitHub · {state} ({})",
            terminal_text(&check.name),
            terminal_text(url)
        ),
        None => format!("  {} · GitHub · {state}", terminal_text(&check.name)),
    }
}

fn github_status_label(status: GitHubCheckStatus) -> &'static str {
    match status {
        GitHubCheckStatus::Queued => "queued",
        GitHubCheckStatus::InProgress => "in progress",
        GitHubCheckStatus::Completed => "completed",
        GitHubCheckStatus::Waiting => "waiting",
        GitHubCheckStatus::Requested => "requested",
        GitHubCheckStatus::Pending => "pending",
    }
}

fn github_conclusion_label(conclusion: GitHubCheckConclusion) -> &'static str {
    match conclusion {
        GitHubCheckConclusion::Success => "succeeded",
        GitHubCheckConclusion::Neutral => "neutral",
        GitHubCheckConclusion::Skipped => "skipped",
        GitHubCheckConclusion::Failure => "failed",
        GitHubCheckConclusion::Cancelled => "cancelled",
        GitHubCheckConclusion::TimedOut => "timed out",
        GitHubCheckConclusion::ActionRequired => "action required",
        GitHubCheckConclusion::Stale => "stale",
        GitHubCheckConclusion::StartupFailure => "startup failure",
    }
}
