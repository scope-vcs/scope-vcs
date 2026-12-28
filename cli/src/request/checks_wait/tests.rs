use super::{Clock, wait_for_ci};
use crate::{
    api::{ErrorCode, ErrorResponse, RequestChecksResponse},
    error::CliError,
};
use serde_json::{Value, json};
use std::{cell::Cell, time::Duration};

struct FakeClock<'a>(&'a Cell<Duration>);

impl Clock for FakeClock<'_> {
    fn elapsed(&self) -> Duration {
        self.0.get()
    }

    fn pause(&mut self, duration: Duration) {
        self.0.set(self.0.get() + duration);
    }
}

fn checks(outcome: &str, status: &str, changes: Value) -> RequestChecksResponse {
    let mut checks = json!({
        "request_id": "req_1", "head_oid": null, "state": "started", "outcome": outcome,
        "message": null, "can_approve": false, "github_push": null, "github_pull_request": null,
        "checks": [{"name": "ci", "status": null, "conclusion": null, "details_url": null, "run": null}],
        "review_bots": [], "review_bots_enforced": false, "changes_github_workflows": false,
        "changes_build_scripts": false, "private_request_on_public_github": false,
        "mergeability": {"status": status, "current_main_oid": null, "request_head_oid": null, "reason": null},
    });
    for (name, value) in changes.as_object().unwrap() {
        checks[name] = value.clone();
    }
    serde_json::from_value(checks).unwrap()
}

fn running() -> RequestChecksResponse {
    checks("pending", "ChecksPending", json!({}))
}

fn refused(code: ErrorCode) -> anyhow::Error {
    CliError::new(ErrorResponse::new(code, "refused")).into()
}

struct Ended {
    exit: u8,
    seconds: u64,
    reads: u32,
}

fn wait(
    first: RequestChecksResponse,
    mut read: impl FnMut(u64) -> anyhow::Result<RequestChecksResponse>,
) -> Ended {
    let (now, reads) = (Cell::new(Duration::ZERO), Cell::new(0));
    let ended = wait_for_ci(first, Duration::from_secs(540), FakeClock(&now), || {
        reads.set(reads.get() + 1);
        read(now.get().as_secs())
    });
    let exit = match ended {
        Ok((_, None)) => 0,
        Ok((_, Some(error))) => crate::error::exit_code(&error.into()),
        Err(error) => crate::error::exit_code(&error),
    };
    Ended {
        exit,
        seconds: now.get().as_secs(),
        reads: reads.get(),
    }
}

#[test]
fn waiting_reads_once_every_ten_seconds_and_outlives_lost_reads() {
    let ended = wait(running(), |now| match now {
        20 => Err(refused(ErrorCode::ServiceUnavailable)),
        30 => Err(anyhow::anyhow!("connection cut halfway")),
        40 => Err(refused(ErrorCode::Internal)),
        0..258 => Ok(running()),
        _ => Ok(checks("clear", "Ready", json!({}))),
    });
    assert_eq!((ended.exit, ended.seconds, ended.reads), (0, 260, 26));
}

#[test]
fn every_ending_other_than_a_pass_has_its_own_exit_code() {
    let ready = |outcome: &str| checks(outcome, "ChecksPending", json!({}));
    let failed_push = json!({"github_push": {"state": "failed", "branch": "b", "error": null}});
    let no_workflow = json!({"message": "No workflows started."});
    for (name, answer, exit, seconds) in [
        ("failed", ready("failed"), 5, 10),
        ("needs approval", ready("awaiting-approval"), 4, 10),
        ("misconfigured", ready("configuration-error"), 4, 10),
        ("closed", checks("pending", "Closed", json!({})), 4, 10),
        ("merged", checks("pending", "Merged", json!({})), 4, 10),
        (
            "not sent",
            checks("pending", "ChecksPending", failed_push),
            4,
            10,
        ),
        (
            "no workflow",
            checks("pending", "ChecksPending", no_workflow),
            4,
            10,
        ),
        (
            "draft without CI",
            checks("pending", "Draft", json!({})),
            4,
            60,
        ),
        ("still running", running(), 6, 540),
    ] {
        let ended = wait(running(), |_| Ok(answer.clone()));
        assert_eq!((ended.exit, ended.seconds), (exit, seconds), "{name}");
    }
}

#[test]
fn losing_access_ends_the_wait_with_the_refusal() {
    for (code, exit) in [
        (ErrorCode::Unauthorized, 3),
        (ErrorCode::Forbidden, 4),
        (ErrorCode::NotFound, 5),
    ] {
        let ended = wait(running(), |_| Err(refused(code)));
        assert_eq!((ended.exit, ended.reads), (exit, 1));
    }
}
