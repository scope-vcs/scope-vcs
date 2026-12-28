use crate::{
    api::{
        ErrorCode, ErrorResponse, RequestChecksOutcome, RequestChecksResponse,
        RequestGitHubPushState, RequestMergeabilityStatus,
    },
    display::terminal_text,
    error::{CliError, ExitCategory},
};
use std::{
    thread,
    time::{Duration, Instant},
};

const READ_EVERY: Duration = Duration::from_secs(10);
const DRAFT_STARTS_WITHIN: Duration = Duration::from_secs(60);

pub(super) trait Clock {
    fn elapsed(&self) -> Duration;
    fn pause(&mut self, duration: Duration);
}

impl Clock for Instant {
    fn elapsed(&self) -> Duration {
        Instant::elapsed(self)
    }

    fn pause(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

enum Standing {
    Passed,
    Running,
    Failed,
    Stuck(String),
}

pub(super) fn wait_for_ci(
    mut checks: RequestChecksResponse,
    limit: Duration,
    mut clock: impl Clock,
    mut read: impl FnMut() -> anyhow::Result<RequestChecksResponse>,
) -> anyhow::Result<(RequestChecksResponse, Option<CliError>)> {
    let mut unread = None;
    loop {
        let waited = clock.elapsed();
        let refusal = match standing(&checks, waited) {
            Standing::Passed => return Ok((checks, None)),
            Standing::Failed => ErrorResponse::new(ErrorCode::Conflict, "CI failed."),
            Standing::Stuck(why) => ErrorResponse::new(ErrorCode::Forbidden, why),
            Standing::Running if waited >= limit => still_running(limit, unread),
            Standing::Running => {
                clock.pause(READ_EVERY.min(limit.saturating_sub(waited)));
                match read() {
                    Ok(latest) => (checks, unread) = (latest, None),
                    Err(error) if may_recover(&error) => unread = Some(error),
                    Err(error) => return Err(error),
                }
                continue;
            }
        };
        return Ok((checks, Some(CliError::new(refusal))));
    }
}

fn standing(checks: &RequestChecksResponse, waited: Duration) -> Standing {
    let message = checks.message.as_deref().map(terminal_text);
    match checks.outcome {
        RequestChecksOutcome::Clear => return Standing::Passed,
        RequestChecksOutcome::Failed => return Standing::Failed,
        RequestChecksOutcome::AwaitingApproval => {
            return Standing::Stuck("CI is waiting for a maintainer to approve it.".to_string());
        }
        RequestChecksOutcome::ConfigurationError => {
            return Standing::Stuck(
                message.unwrap_or_else(|| "CI is not set up correctly.".to_string()),
            );
        }
        RequestChecksOutcome::Pending | RequestChecksOutcome::NotEvaluated => {}
    }
    let undeliverable = checks
        .github_push
        .as_ref()
        .is_some_and(|push| push.state == RequestGitHubPushState::Failed);
    let unstarted = !checks.checks.is_empty() && checks.checks.iter().all(|c| c.status.is_none());
    let status = checks.mergeability.status;
    let stuck = if status == RequestMergeabilityStatus::Closed {
        "The request was closed before CI finished."
    } else if status == RequestMergeabilityStatus::Merged {
        "The request was merged before CI finished."
    } else if undeliverable {
        "Scope could not send this revision to GitHub, so CI cannot start."
    } else if status == RequestMergeabilityStatus::Draft
        && unstarted
        && waited >= DRAFT_STARTS_WITHIN
    {
        "CI has not started for this draft. It may only start after `scope request submit`."
    } else {
        return message.map_or(Standing::Running, Standing::Stuck);
    };
    Standing::Stuck(stuck.to_string())
}

fn still_running(limit: Duration, unread: Option<anyhow::Error>) -> ErrorResponse {
    let mut message = format!(
        "CI had not finished after {} seconds. Run the same command to keep waiting.",
        limit.as_secs()
    );
    if let Some(error) = unread {
        let cause = crate::error::response(&error).message;
        message.push_str(&format!(" The last read failed: {cause}"));
    }
    ErrorResponse::new(ErrorCode::RequestTimeout, message).retryable()
}

fn may_recover(error: &anyhow::Error) -> bool {
    error.downcast_ref::<CliError>().is_none_or(|error| {
        matches!(
            error.exit_category(),
            ExitCategory::Temporary | ExitCategory::Unexpected
        )
    })
}

#[cfg(test)]
mod tests;
