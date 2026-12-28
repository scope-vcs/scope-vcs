use super::super::{
    RepositoryStore,
    entities::{decode_enum, encode_enum},
    github::read_queue::GitHubReadQueue,
    github::workflow_runs::workflow_runs_by_id,
};
use crate::db::sql::RowExt;
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::github::workflow_jobs::{GitHubJobLog, GitHubJobLogState, GitHubWorkflowJob};
use scope_domain::requests::GitHubCheckStatus;
use sea_orm::{ConnectionTrait, FromQueryResult};

#[derive(FromQueryResult)]
pub(super) struct JobRow {
    github_job_id: i64,
    github_run_id: i64,
    run_attempt: i32,
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at_unix: Option<i64>,
    completed_at_unix: Option<i64>,
    html_url: String,
    steps: serde_json::Value,
}

pub(super) const SELECT_JOB: &str =
    "github_job_id, github_run_id, run_attempt, name, status, conclusion,
    started_at_unix, completed_at_unix, html_url, steps";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWorkflowJobReadJob {
    pub read_id: u64,
    pub repo_id: String,
    pub github_repository_id: u64,
    pub github_run_id: u64,
    pub attempts: u32,
    pub generation: u64,
}

#[derive(FromQueryResult)]
struct JobReadRow {
    read_id: i64,
    repo_id: String,
    github_repository_id: i64,
    github_run_id: i64,
    attempts: i32,
    generation: i64,
}

const JOB_READS: GitHubReadQueue = GitHubReadQueue {
    table: "scope_github_workflow_job_reads",
    key: &["repo_id", "github_repository_id", "github_run_id"],
    joined: "",
    joined_on: "",
    returning: "read.read_id, read.repo_id, read.github_repository_id, read.github_run_id, \
        read.attempts, read.generation",
    label: "GitHub jobs read",
};

#[derive(FromQueryResult)]
pub struct GitHubLogSearchRow {
    pub run_id: i64,
    pub job_id: i64,
    pub name: String,
    pub head_oid: String,
    pub text: Option<String>,
    pub lines_before: i32,
    pub truncated: Option<bool>,
    pub over_budget: bool,
}

impl RepositoryStore {
    pub async fn github_log_search_page(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        query: &str,
        before: (i64, i64),
        limit: i64,
        context_chars: i32,
    ) -> Result<Vec<GitHubLogSearchRow>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_all(
                "WITH page AS MATERIALIZED (
             SELECT job.github_run_id AS run_id, job.github_job_id AS job_id,
                    job.name, run.head_oid
               FROM scope_github_workflow_jobs job
               JOIN scope_github_workflow_runs run
                 USING (repo_id, github_repository_id, github_run_id, run_attempt)
              WHERE job.repo_id = $1 AND job.github_repository_id = $2
                AND (job.github_run_id, job.github_job_id) < ($4, $5)
              ORDER BY job.github_run_id DESC, job.github_job_id DESC
              LIMIT $6
             ), sized AS (
                SELECT page.*, log.truncated, log.log_text,
                       sum(coalesce(octet_length(log.log_text), 0)) OVER (
                           ORDER BY run_id DESC, job_id DESC
                       ) > 16 * 1024 * 1024 AS over_budget
                  FROM page LEFT JOIN scope_github_workflow_job_logs log
                    ON log.github_job_id = page.job_id AND log.log_text IS NOT NULL
             ), hits AS MATERIALIZED (
                SELECT *, CASE WHEN NOT over_budget THEN strpos(log_text, $3) END AS pos FROM sized
             )
             SELECT run_id, job_id, name, head_oid, truncated, over_budget,
                    CASE WHEN pos > 0 THEN substr(log_text, pos - $7, length($3) + 2 * $7) END AS text,
                    CASE WHEN pos > $7 THEN
                        length(prefix) - length(replace(prefix, chr(10), ''))
                    ELSE 0 END AS lines_before
               FROM hits
              CROSS JOIN LATERAL (SELECT left(log_text, greatest(0, pos - $7 - 1)) AS prefix) prior
              ORDER BY run_id DESC, job_id DESC",
                [
                    repo_id.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                    query.into(),
                    before.0.into(),
                    before.1.into(),
                    limit.into(),
                    context_chars.into(),
                ],
            )
            .await
    }

    pub async fn queue_github_workflow_job_read(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        github_run_id: u64,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        self.db.pg_run(
            "INSERT INTO scope_github_workflow_job_reads (repo_id, github_repository_id, github_run_id, attempts, generation, next_attempt_at_unix)
             VALUES ($1, $2, $3, 0, 0, $4)
             ON CONFLICT (repo_id, github_repository_id, github_run_id)
             DO UPDATE SET generation = scope_github_workflow_job_reads.generation + 1",
            [
                repo_id.into(),
                github_repository_id.to_i64("GitHub repository id")?.into(),
                github_run_id.to_i64("GitHub workflow run id")?.into(),
                now_unix.to_i64("GitHub jobs read time")?.into(),
            ],
        ).await
    }

    pub async fn claim_due_github_workflow_job_reads(
        &self,
        now_unix: u64,
        lease_until_unix: u64,
        limit: u64,
    ) -> Result<Vec<GitHubWorkflowJobReadJob>, PostgresError> {
        JOB_READS
            .claim_due::<JobReadRow>(self.db.as_ref(), now_unix, lease_until_unix, limit)
            .await?
            .into_iter()
            .map(|row| {
                Ok(GitHubWorkflowJobReadJob {
                    read_id: row.read_id.to_u64("GitHub jobs read id")?,
                    repo_id: row.repo_id,
                    github_repository_id: row
                        .github_repository_id
                        .to_u64("GitHub repository id")?,
                    github_run_id: row.github_run_id.to_u64("GitHub workflow run id")?,
                    attempts: row.attempts.to_u32("GitHub jobs read attempts")?,
                    generation: row.generation.to_u64("GitHub jobs read generation")?,
                })
            })
            .collect()
    }

    pub async fn finish_github_workflow_job_read(
        &self,
        job: &GitHubWorkflowJobReadJob,
        retry_at_unix: Option<u64>,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let claim = vec![
            job.repo_id.clone().into(),
            job.github_repository_id
                .to_i64("GitHub repository id")?
                .into(),
            job.github_run_id.to_i64("GitHub workflow run id")?.into(),
            job.attempts.to_i32("GitHub jobs read attempts")?.into(),
            job.read_id.to_i64("GitHub jobs read id")?.into(),
        ];
        if retry_at_unix.is_none() {
            let mut values = claim.clone();
            values.push(job.generation.to_i64("GitHub jobs read generation")?.into());
            JOB_READS
                .finish(
                    self.db.as_ref(),
                    &["attempts", "read_id", "generation"],
                    values,
                    None,
                )
                .await?;
        }
        JOB_READS
            .finish(
                self.db.as_ref(),
                &["attempts", "read_id"],
                claim,
                Some(retry_at_unix.unwrap_or(now_unix)),
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "save_github_workflow_jobs"))]
    pub async fn save_github_workflow_jobs(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        jobs: &[GitHubWorkflowJob],
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let mut run_ids = jobs.iter().map(|job| job.github_run_id).collect::<Vec<_>>();
        run_ids.sort_unstable();
        run_ids.dedup();
        let runs = workflow_runs_by_id(self.db.as_ref(), &run_ids).await?;
        for job in jobs
            .iter()
            .filter(|job| !job.retention_over(runs.get(&job.github_run_id), now_unix))
        {
            save_job(self.db.as_ref(), repo_id, github_repository_id, job).await?;
        }
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_workflow_jobs"))]
    pub async fn github_workflow_jobs(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        github_run_id: u64,
        run_attempt: u32,
    ) -> Result<Vec<GitHubWorkflowJob>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_all::<JobRow>(
                format!(
                    "SELECT {SELECT_JOB} FROM scope_github_workflow_jobs
                  WHERE repo_id = $1 AND github_repository_id = $2
                    AND github_run_id = $3 AND run_attempt = $4
                  ORDER BY github_job_id"
                ),
                [
                    repo_id.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                    github_run_id.to_i64("GitHub workflow run id")?.into(),
                    run_attempt.to_i32("GitHub run attempt")?.into(),
                ],
            )
            .await?
            .into_iter()
            .map(JobRow::into_domain)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "has_unfinished_github_workflow_jobs"))]
    pub async fn has_unfinished_github_workflow_jobs(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        github_run_id: u64,
        run_attempt: u32,
    ) -> Result<bool, PostgresError> {
        Ok(self
            .db
            .as_ref()
            .pg_scalar::<bool>(
                "SELECT EXISTS (
                SELECT 1 FROM scope_github_workflow_jobs
                 WHERE repo_id = $1 AND github_repository_id = $2
                   AND github_run_id = $3 AND run_attempt = $4
                   AND status <> $5) AS unfinished",
                [
                    repo_id.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                    github_run_id.to_i64("GitHub workflow run id")?.into(),
                    run_attempt.to_i32("GitHub run attempt")?.into(),
                    encode_enum(GitHubCheckStatus::Completed)?.into(),
                ],
            )
            .await?
            .unwrap_or(false))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_workflow_job"))]
    pub async fn github_workflow_job(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        github_run_id: u64,
        github_job_id: u64,
    ) -> Result<Option<GitHubWorkflowJob>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_one::<JobRow>(
                format!(
                    "SELECT {SELECT_JOB} FROM scope_github_workflow_jobs
                  WHERE repo_id = $1 AND github_repository_id = $2
                    AND github_run_id = $3 AND github_job_id = $4"
                ),
                [
                    repo_id.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                    github_run_id.to_i64("GitHub workflow run id")?.into(),
                    github_job_id.to_i64("GitHub job id")?.into(),
                ],
            )
            .await?
            .map(JobRow::into_domain)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_workflow_job_log"))]
    pub async fn github_workflow_job_log(
        &self,
        github_job_id: u64,
    ) -> Result<Option<GitHubJobLogState>, PostgresError> {
        let Some(row) = self
            .db
            .pg_one(
                "SELECT log_text, truncated FROM scope_github_workflow_job_logs
              WHERE github_job_id = $1",
                [github_job_id.to_i64("GitHub job id")?.into()],
            )
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(match row.col("log_text")? {
            Some(text) => GitHubJobLogState::Kept(GitHubJobLog {
                text,
                truncated: row.col("truncated")?,
            }),
            None => GitHubJobLogState::Expired,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_workflow_job_log_kept"))]
    pub async fn github_workflow_job_log_kept(
        &self,
        github_job_id: u64,
    ) -> Result<bool, PostgresError> {
        Ok(self
            .db
            .pg_one(
                "SELECT 1 FROM scope_github_workflow_job_logs
              WHERE github_job_id = $1 AND log_text IS NOT NULL",
                [github_job_id.to_i64("GitHub job id")?.into()],
            )
            .await?
            .is_some())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "save_github_workflow_job_log"))]
    pub async fn save_github_workflow_job_log(
        &self,
        github_job_id: u64,
        log: &GitHubJobLogState,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let (text, truncated) = match log {
            GitHubJobLogState::Kept(log) => (Some(log.text.clone()), log.truncated),
            GitHubJobLogState::Expired => (None, false),
        };
        self.db
            .pg_run(
                "INSERT INTO scope_github_workflow_job_logs
                    (github_job_id, log_text, truncated, stored_at_unix)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT DO NOTHING",
                [
                    github_job_id.to_i64("GitHub job id")?.into(),
                    text.into(),
                    truncated.into(),
                    now_unix.to_i64("GitHub job log time")?.into(),
                ],
            )
            .await
    }
}

async fn save_job<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    github_repository_id: u64,
    job: &GitHubWorkflowJob,
) -> Result<(), PostgresError> {
    let progress = job.progress();
    conn.pg_run(
        "INSERT INTO scope_github_workflow_jobs (github_job_id, repo_id, github_repository_id,
                github_run_id, run_attempt, name, status, conclusion, started_at_unix,
                completed_at_unix, html_url, steps, stage, steps_completed, steps_started)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
             ON CONFLICT (github_job_id) DO UPDATE SET
                repo_id = EXCLUDED.repo_id,
                github_repository_id = EXCLUDED.github_repository_id,
                github_run_id = EXCLUDED.github_run_id, run_attempt = EXCLUDED.run_attempt,
                name = EXCLUDED.name, status = EXCLUDED.status,
                conclusion = EXCLUDED.conclusion,
                started_at_unix = EXCLUDED.started_at_unix,
                completed_at_unix = EXCLUDED.completed_at_unix,
                html_url = EXCLUDED.html_url, steps = EXCLUDED.steps,
                stage = EXCLUDED.stage, steps_completed = EXCLUDED.steps_completed,
                steps_started = EXCLUDED.steps_started
              WHERE (scope_github_workflow_jobs.stage, scope_github_workflow_jobs.steps_completed,
                     scope_github_workflow_jobs.steps_started)
                    <= (EXCLUDED.stage, EXCLUDED.steps_completed, EXCLUDED.steps_started)
                AND (scope_github_workflow_jobs.repo_id = EXCLUDED.repo_id
                     OR EXISTS (
                         SELECT 1 FROM scope_github_connections connection
                          WHERE connection.repo_id = EXCLUDED.repo_id
                            AND connection.github_repository_id = EXCLUDED.github_repository_id
                            AND connection.status = 'Connected'))",
        [
            job.github_job_id.to_i64("GitHub job id")?.into(),
            repo_id.into(),
            github_repository_id.to_i64("GitHub repository id")?.into(),
            job.github_run_id.to_i64("GitHub workflow run id")?.into(),
            job.run_attempt.to_i32("GitHub run attempt")?.into(),
            job.name.clone().into(),
            encode_enum(job.status)?.into(),
            job.conclusion.map(encode_enum).transpose()?.into(),
            job.started_at_unix.to_i64("GitHub job start")?.into(),
            job.completed_at_unix
                .to_i64("GitHub job completion")?
                .into(),
            job.html_url.clone().into(),
            serde_json::to_value(&job.steps)
                .map_err(PostgresError::internal)?
                .into(),
            i16::from(progress.stage).into(),
            progress.steps_completed.to_i32("GitHub job steps")?.into(),
            progress.steps_started.to_i32("GitHub job steps")?.into(),
        ],
    )
    .await
}

impl JobRow {
    pub(super) fn into_domain(self) -> Result<GitHubWorkflowJob, PostgresError> {
        Ok(GitHubWorkflowJob {
            github_job_id: self.github_job_id.to_u64("GitHub job id")?,
            github_run_id: self.github_run_id.to_u64("GitHub workflow run id")?,
            run_attempt: self.run_attempt.to_u32("GitHub run attempt")?,
            name: self.name,
            status: decode_enum(self.status)?,
            conclusion: self.conclusion.map(decode_enum).transpose()?,
            started_at_unix: self.started_at_unix.to_u64("GitHub job start")?,
            completed_at_unix: self.completed_at_unix.to_u64("GitHub job completion")?,
            html_url: self.html_url,
            steps: serde_json::from_value(self.steps).map_err(PostgresError::internal)?,
        })
    }
}

#[cfg(test)]
mod tests;
