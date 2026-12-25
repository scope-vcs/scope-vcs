use super::super::{RepositoryStore, github::read_queue::GitHubReadQueue};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use sea_orm::FromQueryResult;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubJobLogReadJob {
    pub repo_id: String,
    pub github_repository_id: u64,
    pub github_run_id: u64,
    pub github_job_id: u64,
    pub attempts: u32,
}

const OPENED_LOG_HEAD_START_SECS: u64 = 60 * 60;

#[derive(FromQueryResult)]
struct LogReadRow {
    repo_id: String,
    github_repository_id: i64,
    github_run_id: i64,
    github_job_id: i64,
    attempts: i32,
}

const LOG_READS: GitHubReadQueue = GitHubReadQueue {
    table: "scope_github_workflow_job_log_reads",
    key: &["github_job_id"],
    joined: ", scope_github_workflow_jobs job",
    joined_on: " AND job.github_job_id = read.github_job_id",
    returning: "job.repo_id, job.github_repository_id, job.github_run_id, read.github_job_id, read.attempts",
    label: "GitHub job log read",
};

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "queue_github_job_log_reads"))]
    pub async fn queue_github_job_log_reads(
        &self,
        github_job_ids: &[u64],
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let job_ids = github_job_ids
            .iter()
            .map(|job_id| job_id.to_i64("GitHub job id"))
            .collect::<Result<Vec<_>, _>>()?;
        self.db
            .pg_run(
                "INSERT INTO scope_github_workflow_job_log_reads
                    (github_job_id, attempts, next_attempt_at_unix)
                 SELECT queued.github_job_id, 0, $2
                   FROM unnest($1::bigint[]) AS queued(github_job_id)
                  WHERE EXISTS (SELECT 1 FROM scope_github_workflow_jobs job
                                 WHERE job.github_job_id = queued.github_job_id)
                    AND NOT EXISTS (SELECT 1 FROM scope_github_workflow_job_logs log
                                     WHERE log.github_job_id = queued.github_job_id)
                 ON CONFLICT DO NOTHING",
                [
                    job_ids.into(),
                    now_unix.to_i64("GitHub job log read time")?.into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "move_github_job_log_read_ahead"))]
    pub async fn move_github_job_log_read_ahead(
        &self,
        github_job_id: u64,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let ahead_at_unix = now_unix.saturating_sub(OPENED_LOG_HEAD_START_SECS);
        self.db
            .pg_run(
                "UPDATE scope_github_workflow_job_log_reads SET next_attempt_at_unix = $2
                  WHERE github_job_id = $1
                    AND next_attempt_at_unix > $2 AND next_attempt_at_unix <= $3",
                [
                    github_job_id.to_i64("GitHub job id")?.into(),
                    ahead_at_unix.to_i64("GitHub job log read time")?.into(),
                    now_unix.to_i64("GitHub job log read time")?.into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_github_job_log_reads"))]
    pub async fn claim_due_github_job_log_reads(
        &self,
        now_unix: u64,
        retry_at_unix: u64,
        limit: u64,
    ) -> Result<Vec<GitHubJobLogReadJob>, PostgresError> {
        LOG_READS
            .claim_due::<LogReadRow>(self.db.as_ref(), now_unix, retry_at_unix, limit)
            .await?
            .into_iter()
            .map(|row| {
                Ok(GitHubJobLogReadJob {
                    repo_id: row.repo_id,
                    github_repository_id: row
                        .github_repository_id
                        .to_u64("GitHub repository id")?,
                    github_run_id: row.github_run_id.to_u64("GitHub workflow run id")?,
                    github_job_id: row.github_job_id.to_u64("GitHub job id")?,
                    attempts: row.attempts.to_u32("GitHub job log read attempts")?,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "finish_github_job_log_read"))]
    pub async fn finish_github_job_log_read(
        &self,
        read: &GitHubJobLogReadJob,
        retry_at_unix: Option<u64>,
    ) -> Result<(), PostgresError> {
        LOG_READS
            .finish(
                self.db.as_ref(),
                &["attempts"],
                vec![
                    read.github_job_id.to_i64("GitHub job id")?.into(),
                    read.attempts.to_i32("GitHub job log read attempts")?.into(),
                ],
                retry_at_unix,
            )
            .await
    }
}
