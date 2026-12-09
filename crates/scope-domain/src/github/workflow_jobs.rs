use crate::{
    github::connection::GitHubRepositoryVisibility,
    github::workflow_runs::GitHubWorkflowRun,
    repository::access::RepositoryAccess,
    requests::{GitHubCheckConclusion, GitHubCheckStatus, github_retry_at},
    views::Views,
};
use serde::{Deserialize, Serialize};

pub const GITHUB_JOBS_READ_INTERVAL_SECS: u64 = 30;
pub const GITHUB_JOB_LOG_LIMIT_BYTES: usize = 1024 * 1024;
const GITHUB_JOB_LOG_PUBLISH_GRACE_SECS: u64 = 10 * 60;
const GITHUB_UNFINISHED_JOBS_GIVE_UP_SECS: u64 = 10 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWorkflowJob {
    pub github_job_id: u64,
    pub github_run_id: u64,
    pub run_attempt: u32,
    pub name: String,
    pub status: GitHubCheckStatus,
    pub conclusion: Option<GitHubCheckConclusion>,
    pub started_at_unix: Option<u64>,
    pub completed_at_unix: Option<u64>,
    pub html_url: String,
    pub steps: Vec<GitHubWorkflowStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubWorkflowStep {
    pub number: u32,
    pub name: String,
    pub status: GitHubCheckStatus,
    pub conclusion: Option<GitHubCheckConclusion>,
    pub started_at_unix: Option<u64>,
    pub completed_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitHubWorkflowJobProgress {
    pub stage: u8,
    pub steps_completed: u32,
    pub steps_started: u32,
}

impl GitHubWorkflowJob {
    pub fn is_completed(&self) -> bool {
        self.status == GitHubCheckStatus::Completed
    }

    pub fn ran(&self) -> bool {
        self.conclusion != Some(GitHubCheckConclusion::Skipped) && !self.steps.is_empty()
    }

    pub fn has_readable_log(&self) -> bool {
        self.is_completed() && self.ran()
    }

    pub fn log_is_read_when_it_finishes(&self) -> bool {
        self.has_readable_log()
            && matches!(
                self.conclusion,
                Some(GitHubCheckConclusion::Failure | GitHubCheckConclusion::TimedOut)
            )
    }

    pub fn failed(&self) -> bool {
        self.conclusion
            .is_some_and(GitHubCheckConclusion::is_failure)
    }

    pub fn missing_log_is_final(&self, now_unix: u64) -> bool {
        self.completed_at_unix.is_some_and(|completed_at_unix| {
            now_unix >= completed_at_unix.saturating_add(GITHUB_JOB_LOG_PUBLISH_GRACE_SECS)
        })
    }

    pub fn progress(&self) -> GitHubWorkflowJobProgress {
        let reached = |stage: u8| {
            let steps = self
                .steps
                .iter()
                .filter(|step| step.status.stage() >= stage);
            u32::try_from(steps.count()).unwrap_or(u32::MAX)
        };
        GitHubWorkflowJobProgress {
            stage: self.status.stage(),
            steps_completed: reached(2),
            steps_started: reached(1),
        }
    }
}

pub fn github_opening_job<'a>(
    run: &GitHubWorkflowRun,
    jobs: &'a [GitHubWorkflowJob],
) -> Option<&'a GitHubWorkflowJob> {
    jobs.iter()
        .find(|job| job.failed())
        .or_else(|| {
            jobs.iter()
                .find(|job| !run.is_completed() && job.status == GitHubCheckStatus::InProgress)
        })
        .or_else(|| jobs.first())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitHubJobsRead {
    pub run_attempt: u32,
    pub read_at_unix: u64,
}

pub fn github_jobs_need_read(
    run: &GitHubWorkflowRun,
    last_read: Option<GitHubJobsRead>,
    jobs: &[GitHubWorkflowJob],
    now_unix: u64,
) -> bool {
    if run.retention_over(now_unix) {
        return false;
    }
    let Some(read) = last_read.filter(|read| read.run_attempt == run.run_attempt) else {
        return true;
    };
    let interval_passed = now_unix
        >= read
            .read_at_unix
            .saturating_add(GITHUB_JOBS_READ_INTERVAL_SECS);
    if !run.is_completed() || jobs.is_empty() {
        return interval_passed;
    }
    let finished_since_read = read.read_at_unix < run.updated_at_unix;
    if jobs.iter().all(GitHubWorkflowJob::is_completed) {
        return finished_since_read;
    }
    finished_since_read
        || (interval_passed
            && now_unix
                < run
                    .updated_at_unix
                    .saturating_add(GITHUB_UNFINISHED_JOBS_GIVE_UP_SECS))
}

pub fn github_jobs_not_read_yet(
    run: &GitHubWorkflowRun,
    last_read: Option<GitHubJobsRead>,
    has_jobs: bool,
    connected: bool,
    read_queued: bool,
    now_unix: u64,
) -> bool {
    connected
        && !has_jobs
        && !run.retention_over(now_unix)
        && (read_queued || !last_read.is_some_and(|read| read.run_attempt == run.run_attempt))
}

pub fn github_jobs_retry_at(attempts: u32, now_unix: u64) -> u64 {
    github_retry_at(attempts.clamp(1, 4), now_unix).unwrap_or(now_unix.saturating_add(30 * 60))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubJobLogState {
    Kept(GitHubJobLog),
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubJobLog {
    pub text: String,
    pub truncated: bool,
}

impl GitHubJobLog {
    pub fn from_tail(tail: &[u8], truncated: bool) -> Self {
        let start = tail.len().saturating_sub(GITHUB_JOB_LOG_LIMIT_BYTES);
        let truncated = truncated || start > 0;
        let mut kept = &tail[start..];
        if truncated && let Some(newline) = kept.iter().position(|byte| *byte == b'\n') {
            kept = &kept[newline + 1..];
        }
        Self {
            text: String::from_utf8_lossy(kept).replace('\0', ""),
            truncated,
        }
    }
}

pub fn github_run_visible(
    access: &RepositoryAccess,
    views: &Views,
    github_visibility: GitHubRepositoryVisibility,
    request_visible: bool,
) -> bool {
    access.ensure_run_reader(views).is_ok()
        || (request_visible && github_visibility != GitHubRepositoryVisibility::Private)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::workflow_retention::GITHUB_WORKFLOW_RETENTION_SECS;

    fn run(status: GitHubCheckStatus, updated_at_unix: u64) -> GitHubWorkflowRun {
        GitHubWorkflowRun {
            github_run_id: 1,
            workflow_name: "ci".into(),
            head_branch: Some("main".into()),
            head_oid: "a".repeat(40),
            event: "push".into(),
            status,
            conclusion: (status == GitHubCheckStatus::Completed)
                .then_some(GitHubCheckConclusion::Success),
            html_url: "https://github.com/octo/repo/actions/runs/1".into(),
            check_suite_id: Some(5),
            run_started_at_unix: Some(10),
            run_attempt: 2,
            updated_at_unix,
        }
    }

    fn step(number: u32, status: GitHubCheckStatus) -> GitHubWorkflowStep {
        GitHubWorkflowStep {
            number,
            name: format!("step {number}"),
            status,
            conclusion: (status == GitHubCheckStatus::Completed)
                .then_some(GitHubCheckConclusion::Success),
            started_at_unix: None,
            completed_at_unix: None,
        }
    }

    fn job(status: GitHubCheckStatus, steps: Vec<GitHubWorkflowStep>) -> GitHubWorkflowJob {
        GitHubWorkflowJob {
            github_job_id: 7,
            github_run_id: 1,
            run_attempt: 1,
            name: "build".into(),
            status,
            conclusion: (status == GitHubCheckStatus::Completed)
                .then_some(GitHubCheckConclusion::Success),
            started_at_unix: None,
            completed_at_unix: None,
            html_url: "https://github.com/octo/repo/actions/runs/1/job/7".into(),
            steps,
        }
    }

    #[test]
    fn a_job_read_reporting_less_cannot_replace_one_reporting_more() {
        use GitHubCheckStatus::{Completed, InProgress, Queued};
        let queued = job(Queued, vec![]);
        let first_step = job(InProgress, vec![step(1, InProgress), step(2, Queued)]);
        let second_step = job(InProgress, vec![step(1, Completed), step(2, InProgress)]);
        let done = job(Completed, vec![step(1, Completed), step(2, Completed)]);
        assert!(queued.progress() < first_step.progress());
        assert!(first_step.progress() < second_step.progress());
        assert!(second_step.progress() < done.progress());
    }

    #[test]
    fn jobs_are_read_for_a_new_attempt_a_stale_unfinished_or_jobless_run_and_a_run_finished_since_until_retention_ends()
     {
        let settled = [job(GitHubCheckStatus::Completed, vec![])];
        let running = run(GitHubCheckStatus::InProgress, 100);
        assert!(github_jobs_need_read(&running, None, &settled, 100));
        let read = |run_attempt, read_at_unix| {
            Some(GitHubJobsRead {
                run_attempt,
                read_at_unix,
            })
        };
        assert!(github_jobs_need_read(&running, read(1, 100), &settled, 100));
        assert!(!github_jobs_need_read(
            &running,
            read(2, 100),
            &settled,
            129
        ));
        assert!(github_jobs_need_read(&running, read(2, 100), &settled, 130));
        let completed = run(GitHubCheckStatus::Completed, 200);
        assert!(github_jobs_need_read(
            &completed,
            read(2, 150),
            &settled,
            1_000
        ));
        assert!(!github_jobs_need_read(
            &completed,
            read(2, 200),
            &settled,
            1_000
        ));
        assert!(!github_jobs_need_read(&completed, read(2, 200), &[], 229));
        assert!(github_jobs_need_read(&completed, read(2, 200), &[], 230));
        let over = 200 + GITHUB_WORKFLOW_RETENTION_SECS;
        assert!(github_jobs_need_read(&completed, None, &[], over - 1));
        assert!(!github_jobs_need_read(&completed, None, &[], over));
    }

    #[test]
    fn a_finished_run_rereads_a_job_left_unfinished_every_interval_until_it_gives_up() {
        use GitHubCheckStatus::{Completed, InProgress};
        let completed = run(Completed, 200);
        let stale = [job(Completed, vec![]), job(InProgress, vec![])];
        let read = |read_at_unix| {
            Some(GitHubJobsRead {
                run_attempt: 2,
                read_at_unix,
            })
        };
        assert!(github_jobs_need_read(&completed, read(150), &stale, 160));
        assert!(!github_jobs_need_read(&completed, read(200), &stale, 229));
        assert!(github_jobs_need_read(&completed, read(200), &stale, 230));
        let gives_up = 200 + GITHUB_UNFINISHED_JOBS_GIVE_UP_SECS;
        assert!(github_jobs_need_read(
            &completed,
            read(500),
            &stale,
            gives_up - 1
        ));
        assert!(!github_jobs_need_read(
            &completed,
            read(700),
            &stale,
            gives_up
        ));
    }

    #[test]
    fn a_job_that_was_skipped_or_ran_no_steps_wrote_no_log() {
        use GitHubCheckStatus::Completed;
        let finished = job(Completed, vec![step(1, Completed)]);
        assert!(finished.ran());
        let skipped = GitHubWorkflowJob {
            conclusion: Some(GitHubCheckConclusion::Skipped),
            ..finished
        };
        assert!(!skipped.ran());
        let cancelled_before_a_runner = GitHubWorkflowJob {
            conclusion: Some(GitHubCheckConclusion::Cancelled),
            ..job(Completed, vec![])
        };
        assert!(!cancelled_before_a_runner.ran());
    }

    #[test]
    fn every_finished_job_that_ran_has_a_readable_log_and_failures_are_read_as_they_finish() {
        use GitHubCheckStatus::{Completed, InProgress};
        let with = |conclusion, steps| GitHubWorkflowJob {
            conclusion: Some(conclusion),
            ..job(Completed, steps)
        };
        let ran = || vec![step(1, Completed)];
        assert!(with(GitHubCheckConclusion::Failure, ran()).has_readable_log());
        assert!(with(GitHubCheckConclusion::Success, ran()).has_readable_log());
        assert!(with(GitHubCheckConclusion::Cancelled, ran()).has_readable_log());
        assert!(!with(GitHubCheckConclusion::Failure, vec![]).has_readable_log());
        assert!(!job(InProgress, ran()).has_readable_log());
        assert!(with(GitHubCheckConclusion::Failure, ran()).log_is_read_when_it_finishes());
        assert!(with(GitHubCheckConclusion::TimedOut, ran()).log_is_read_when_it_finishes());
        assert!(!with(GitHubCheckConclusion::Success, ran()).log_is_read_when_it_finishes());
        assert!(!with(GitHubCheckConclusion::Cancelled, ran()).log_is_read_when_it_finishes());
        assert!(!with(GitHubCheckConclusion::Failure, vec![]).log_is_read_when_it_finishes());
    }

    #[test]
    fn a_run_opens_on_its_first_failed_job_then_a_running_one_then_its_first() {
        use GitHubCheckStatus::{Completed, InProgress, Queued};
        let numbered = |id, job: GitHubWorkflowJob| GitHubWorkflowJob {
            github_job_id: id,
            ..job
        };
        let cancelled = GitHubWorkflowJob {
            conclusion: Some(GitHubCheckConclusion::Cancelled),
            ..job(Completed, vec![])
        };
        let in_progress = run(InProgress, 100);
        let opening = |jobs: &[GitHubWorkflowJob]| {
            github_opening_job(&in_progress, jobs).map(|job| job.github_job_id)
        };
        let passed = numbered(1, job(Completed, vec![]));
        let running = numbered(2, job(InProgress, vec![]));
        let queued = numbered(3, job(Queued, vec![]));
        assert_eq!(
            opening(&[
                passed.clone(),
                running.clone(),
                numbered(4, cancelled.clone()),
                numbered(5, cancelled)
            ]),
            Some(4)
        );
        assert_eq!(opening(&[passed.clone(), queued.clone(), running]), Some(2));
        assert_eq!(opening(&[queued, passed]), Some(3));
        assert_eq!(opening(&[]), None);
    }

    #[test]
    fn a_finished_run_opens_on_its_first_job_rather_than_one_left_running() {
        use GitHubCheckStatus::{Completed, InProgress};
        let passed = GitHubWorkflowJob {
            github_job_id: 1,
            ..job(Completed, vec![])
        };
        let running = GitHubWorkflowJob {
            github_job_id: 2,
            ..job(InProgress, vec![])
        };
        let failed = GitHubWorkflowJob {
            github_job_id: 3,
            conclusion: Some(GitHubCheckConclusion::Failure),
            ..job(Completed, vec![])
        };
        let completed = run(Completed, 200);
        let opening = |jobs: &[GitHubWorkflowJob]| {
            github_opening_job(&completed, jobs).map(|job| job.github_job_id)
        };
        assert_eq!(opening(&[passed.clone(), running.clone()]), Some(1));
        assert_eq!(opening(&[passed, running, failed]), Some(3));
    }

    #[test]
    fn github_gets_a_grace_period_to_publish_a_finished_jobs_log() {
        let finished = GitHubWorkflowJob {
            completed_at_unix: Some(1_000),
            ..job(GitHubCheckStatus::Completed, vec![])
        };
        let grace_ends = 1_000 + GITHUB_JOB_LOG_PUBLISH_GRACE_SECS;
        assert!(!finished.missing_log_is_final(grace_ends - 1));
        assert!(finished.missing_log_is_final(grace_ends));
        let completion_unknown = GitHubWorkflowJob {
            completed_at_unix: None,
            ..finished
        };
        assert!(!completion_unknown.missing_log_is_final(u64::MAX));
    }

    #[test]
    fn an_empty_attempt_is_pending_until_its_first_successful_read() {
        let run = run(GitHubCheckStatus::Completed, 200);
        let read = |run_attempt| {
            Some(GitHubJobsRead {
                run_attempt,
                read_at_unix: 200,
            })
        };
        assert!(github_jobs_not_read_yet(
            &run, None, false, true, false, 200
        ));
        assert!(github_jobs_not_read_yet(
            &run,
            read(1),
            false,
            true,
            false,
            200
        ));
        assert!(!github_jobs_not_read_yet(
            &run,
            read(2),
            false,
            true,
            false,
            200
        ));
        assert!(!github_jobs_not_read_yet(
            &run, None, true, true, false, 200
        ));
        assert!(!github_jobs_not_read_yet(
            &run, None, false, false, false, 200
        ));
        assert!(github_jobs_not_read_yet(
            &run,
            read(2),
            false,
            true,
            true,
            200
        ));
        let over = 200 + GITHUB_WORKFLOW_RETENTION_SECS;
        assert!(github_jobs_not_read_yet(
            &run,
            None,
            false,
            true,
            true,
            over - 1
        ));
        assert!(!github_jobs_not_read_yet(
            &run, None, false, true, true, over
        ));
    }

    #[test]
    fn a_pending_jobs_read_keeps_retrying_after_the_normal_github_limit() {
        assert_eq!(github_jobs_retry_at(1, 100), 130);
        assert_eq!(github_jobs_retry_at(5, 100), 1900);
    }

    #[test]
    fn a_cut_log_keeps_its_end_from_the_first_whole_line() {
        let whole = GitHubJobLog::from_tail(b"one\ntwo\n", false);
        assert_eq!(
            whole,
            GitHubJobLog {
                text: "one\ntwo\n".into(),
                truncated: false
            }
        );
        let cut = GitHubJobLog::from_tail(b"ne\ntwo\n", true);
        assert_eq!(
            cut,
            GitHubJobLog {
                text: "two\n".into(),
                truncated: true
            }
        );
        let mut long = b"head\n".to_vec();
        long.extend(std::iter::repeat_n(b'x', GITHUB_JOB_LOG_LIMIT_BYTES - 4));
        long.extend(b"\ntail\n");
        let kept = GitHubJobLog::from_tail(&long, false);
        assert!(kept.truncated);
        assert_eq!(kept.text, "tail\n");
    }

    #[test]
    fn runs_of_a_public_github_repository_open_to_whoever_sees_their_request() {
        use crate::repository::access::RepositoryActor;
        use crate::views::{ViewId, Views};
        let views = Views::builtin();
        let viewer = |actor, view: ViewId| crate::requests::fixtures::access(actor, view, false);
        let public = GitHubRepositoryVisibility::Public { acknowledged: true };
        let private = GitHubRepositoryVisibility::Private;
        for visibility in [public, private] {
            for actor in [RepositoryActor::Member, RepositoryActor::Owner] {
                assert!(github_run_visible(
                    &viewer(actor, ViewId::private()),
                    &views,
                    visibility,
                    false
                ));
            }
            assert!(!github_run_visible(
                &viewer(RepositoryActor::Member, ViewId::public()),
                &views,
                visibility,
                false
            ));
        }
        for actor in [RepositoryActor::Public, RepositoryActor::Member] {
            assert!(github_run_visible(
                &viewer(actor, ViewId::public()),
                &views,
                public,
                true
            ));
            assert!(!github_run_visible(
                &viewer(actor, ViewId::public()),
                &views,
                private,
                true
            ));
        }
        assert!(!github_run_visible(
            &viewer(RepositoryActor::Public, ViewId::public()),
            &views,
            public,
            false
        ));
    }
}
