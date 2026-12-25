use crate::error::CliError;
use scope_api_contract::ErrorCode;
use std::time::Duration;

const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(4),
    Duration::from_secs(10),
];
const IMMEDIATE_RETRY_DELAYS: [Duration; 3] = [Duration::ZERO; 3];

pub(super) fn with_git_retries<T>(
    operation: impl FnMut() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let delays = if cfg!(test) {
        &IMMEDIATE_RETRY_DELAYS
    } else {
        &RETRY_DELAYS
    };
    retry_with_delays(delays, std::thread::sleep, announce_retry, operation)
}

fn announce_retry(delay: Duration, next_attempt: usize, attempts: usize) {
    if !crate::execution::json() {
        eprintln!(
            "Scope Git remote is temporarily unavailable; retrying in {}s (attempt {next_attempt} of {attempts})",
            delay.as_secs()
        );
    }
}

fn retry_with_delays<T>(
    delays: &[Duration],
    mut wait: impl FnMut(Duration),
    mut announce: impl FnMut(Duration, usize, usize),
    mut operation: impl FnMut() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let attempts = delays.len() + 1;
    let mut delays = delays.iter();
    loop {
        let error = match operation() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let Some(&delay) = delays.next() else {
            return Err(error);
        };
        let Some(code) = retryable_code(&error) else {
            return Err(error);
        };
        if code == ErrorCode::Conflict {
            continue;
        }
        let next_attempt = attempts - delays.len();
        announce(delay, next_attempt, attempts);
        wait(delay);
    }
}

fn retryable_code(error: &anyhow::Error) -> Option<ErrorCode> {
    let response = error.downcast_ref::<CliError>()?.response();
    response.retryable.then_some(response.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unavailable() -> anyhow::Error {
        CliError::git_failure(
            "git fetch failed",
            "fatal: unable to access: The requested URL returned error: 503",
        )
        .into()
    }

    struct Run {
        waits: Vec<Duration>,
        announcements: usize,
        result: anyhow::Result<usize>,
    }

    fn run(mut outcomes: Vec<anyhow::Result<()>>, delays: &[Duration]) -> Run {
        outcomes.reverse();
        let mut calls = 0;
        let mut waits = Vec::new();
        let mut announcements = 0;
        let result = retry_with_delays(
            delays,
            |delay| waits.push(delay),
            |_, _, _| announcements += 1,
            || {
                calls += 1;
                outcomes.pop().unwrap().map(|()| calls)
            },
        );
        Run {
            waits,
            announcements,
            result,
        }
    }

    #[test]
    fn a_temporary_failure_is_retried_until_it_succeeds() {
        let run = run(
            vec![Err(unavailable()), Err(unavailable()), Ok(())],
            &RETRY_DELAYS,
        );
        assert_eq!(run.result.unwrap(), 3);
        assert_eq!(run.waits, [RETRY_DELAYS[0], RETRY_DELAYS[1]]);
        assert_eq!(run.announcements, 2);
    }
}
