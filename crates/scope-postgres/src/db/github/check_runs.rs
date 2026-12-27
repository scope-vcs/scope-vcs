use super::super::{
    RequestStore,
    entities::{decode_enum, encode_enum},
};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::{
    requests::{
        GitHubCheckRun, Request, RequestCheckEvaluation, RequestChecksOutcome,
        request_checks_outcome,
    },
    views::ViewId,
};
use sea_orm::{ConnectionTrait, FromQueryResult, TransactionTrait, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubCheckCommit {
    pub repo_id: String,
    pub github_repository_id: u64,
    pub commit_oid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledGitHubCheck {
    pub request_id: String,
    pub outcome: &'static str,
    pub tests_check_commit: bool,
    pub elapsed_seconds: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AppliedGitHubCheckRead {
    pub settled: Vec<SettledGitHubCheck>,
    pub changes: GitHubCheckChanges,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GitHubCheckChanges {
    names: Vec<String>,
    first_or_no_runs: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubCheckRefreshCandidate {
    pub commit: GitHubCheckCommit,
    pub request_id: String,
    pub head_oid: String,
}

#[derive(FromQueryResult)]
struct CandidateRow {
    repo_id: String,
    github_repository_id: i64,
    request_id: String,
    head_oid: String,
    tested_oid: String,
}

impl GitHubCheckCommit {
    fn key_values(&self) -> Result<Vec<Value>, PostgresError> {
        Ok(vec![
            self.repo_id.clone().into(),
            self.github_repository_id
                .to_i64("GitHub repository id")?
                .into(),
            self.commit_oid.clone().into(),
        ])
    }
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_github_check_read"))]
    pub async fn start_github_check_read(
        &self,
        commit: &GitHubCheckCommit,
    ) -> Result<u64, PostgresError> {
        let row = self
            .db
            .pg_one(
                "INSERT INTO scope_github_check_refreshes (repo_id, github_repository_id,
                    commit_oid, next_read_at_unix, started_reads, applied_read)
                 VALUES ($1, $2, $3, 0, 1, 0)
                 ON CONFLICT (repo_id, github_repository_id, commit_oid) DO UPDATE
                    SET started_reads = scope_github_check_refreshes.started_reads + 1
                 RETURNING started_reads",
                commit.key_values()?,
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("GitHub check read was not numbered"))?;
        row.u64("started_reads", "GitHub check read")
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_old_github_check_read"))]
    pub async fn start_old_github_check_read(
        &self,
        commit: &GitHubCheckCommit,
        started_by_unix: u64,
    ) -> Result<Option<u64>, PostgresError> {
        let mut values = commit.key_values()?;
        values.push(started_by_unix.to_i64("GitHub check read time")?.into());
        self.db
            .pg_one(
                "UPDATE scope_github_check_refreshes SET started_reads = started_reads + 1
                  WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3
                    AND started_reads = applied_read AND applied_read_started_at_unix <= $4
                 RETURNING started_reads",
                values,
            )
            .await?
            .map(|row| row.u64("started_reads", "GitHub check read"))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "apply_github_check_read"))]
    pub async fn apply_github_check_read(
        &self,
        commit: &GitHubCheckCommit,
        read: u64,
        started_at_unix: u64,
        runs: &[GitHubCheckRun],
    ) -> Result<Option<AppliedGitHubCheckRead>, PostgresError> {
        let tx = self.db.begin().await?;
        let applied = tx
            .pg_one(
                "SELECT applied_read FROM scope_github_check_refreshes
                  WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3
                  FOR UPDATE",
                commit.key_values()?,
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("GitHub check read was not started"))?
            .col::<i64>("applied_read")?;
        if applied.to_u64("GitHub check read")? >= read {
            return Ok(None);
        }
        let evaluations = current_github_evaluations_testing_in_tx(
            &tx,
            &commit.repo_id,
            &commit.commit_oid,
            commit.github_repository_id,
        )
        .await?;
        let previous_pending = if evaluations.is_empty() {
            Vec::new()
        } else {
            let previous_results = super::super::request_checks::request_check_results(
                &tx,
                &commit.repo_id,
                &evaluations,
            )
            .await?;
            evaluations
                .into_iter()
                .filter(|evaluation| {
                    request_checks_outcome(
                        &evaluation.request_id,
                        &evaluation.head_oid,
                        Some(evaluation),
                        &previous_results,
                    ) == RequestChecksOutcome::Pending
                })
                .collect::<Vec<_>>()
        };
        let started_at = started_at_unix.to_i64("GitHub check read time")?;
        let changes = store_commit_check_runs(&tx, commit, started_at, runs).await?;
        let mut values = commit.key_values()?;
        values.extend([read.to_i64("GitHub check read")?.into(), started_at.into()]);
        tx.pg_exec(
            "UPDATE scope_github_check_refreshes
                SET applied_read = $4, applied_read_started_at_unix = $5
              WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3",
            values,
        )
        .await?;
        let settled = if previous_pending.is_empty() {
            Vec::new()
        } else {
            let current_results = super::super::request_checks::request_check_results(
                &tx,
                &commit.repo_id,
                &previous_pending,
            )
            .await?;
            previous_pending
                .iter()
                .filter_map(|evaluation| {
                    let outcome = match request_checks_outcome(
                        &evaluation.request_id,
                        &evaluation.head_oid,
                        Some(evaluation),
                        &current_results,
                    ) {
                        RequestChecksOutcome::Clear => "clear",
                        RequestChecksOutcome::Failed => "failed",
                        RequestChecksOutcome::NotEvaluated
                        | RequestChecksOutcome::AwaitingApproval
                        | RequestChecksOutcome::Pending
                        | RequestChecksOutcome::ConfigurationError => return None,
                    };
                    Some(SettledGitHubCheck {
                        request_id: evaluation.request_id.clone(),
                        outcome,
                        tests_check_commit: evaluation.tests_check_commit(),
                        elapsed_seconds: started_at_unix.saturating_sub(evaluation.updated_at_unix),
                    })
                })
                .collect()
        };
        tx.commit().await?;
        Ok(Some(AppliedGitHubCheckRead { settled, changes }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_check_changes_shown"))]
    pub async fn github_check_changes_shown(
        &self,
        commit: &GitHubCheckCommit,
        changes: &GitHubCheckChanges,
    ) -> Result<bool, PostgresError> {
        if changes.first_or_no_runs {
            return Ok(true);
        }
        self.db
            .pg_one(
                "SELECT coalesce(bool_or(EXISTS (
                            SELECT 1 FROM jsonb_array_elements(evaluation.checks) required
                             WHERE required ->> 'name' = ANY($3::text[]))), true) AS shown
                   FROM scope_requests request
                   JOIN scope_request_check_evaluations evaluation
                     ON request.id = evaluation.request_id
                    AND request.current_check_evaluation_id = evaluation.id
                  WHERE request.repo_id = $1 AND evaluation.tested_oid = $2
                    AND jsonb_array_length(evaluation.checks) > 0",
                [
                    commit.repo_id.clone().into(),
                    commit.commit_oid.clone().into(),
                    changes.names.clone().into(),
                ],
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("shown checks query returned no row"))?
            .col("shown")
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "settled_github_check_read_started_at"))]
    pub async fn settled_github_check_read_started_at(
        &self,
        commit: &GitHubCheckCommit,
    ) -> Result<Option<u64>, PostgresError> {
        let Some(row) = self
            .db
            .pg_one(
                "SELECT applied_read_started_at_unix FROM scope_github_check_refreshes
                  WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3
                    AND started_reads = applied_read",
                commit.key_values()?,
            )
            .await?
        else {
            return Ok(None);
        };
        row.opt_u64("applied_read_started_at_unix", "GitHub check read time")
    }

    pub async fn requests_testing_github_commit(
        &self,
        repo_id: &str,
        commit_oid: &str,
    ) -> Result<Vec<Request>, PostgresError> {
        self.db.as_ref().pg_model_all::<super::super::entities::request::Model>(
            "SELECT request.* FROM scope_requests request
             JOIN scope_request_check_evaluations evaluation
               ON request.id = evaluation.request_id AND request.current_check_evaluation_id = evaluation.id
             WHERE request.repo_id = $1 AND evaluation.tested_oid = $2
               AND jsonb_array_length(evaluation.checks) > 0
             ORDER BY request.id",
            [repo_id.into(), commit_oid.into()],
        )
        .await?
        .into_iter()
        .map(super::super::entities::request::Model::try_into_domain)
        .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "views_that_tested_github_commit"))]
    pub async fn views_that_tested_github_commit(
        &self,
        repo_id: &str,
        commit_oid: &str,
    ) -> Result<Vec<ViewId>, PostgresError> {
        self.db
            .pg_all(
                "SELECT DISTINCT request.audience FROM scope_requests request
                   JOIN scope_request_check_evaluations evaluation ON request.id = evaluation.request_id
                  WHERE request.repo_id = $1 AND evaluation.tested_oid = $2",
                [repo_id.into(), commit_oid.into()],
            )
            .await?
            .iter()
            .map(|row| ViewId::parse(&row.col::<String>("audience")?).map_err(PostgresError::internal))
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "current_github_evaluations_testing"))]
    pub async fn current_github_evaluations_testing(
        &self,
        repo_id: &str,
        commit_oid: &str,
    ) -> Result<Vec<RequestCheckEvaluation>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_all::<super::super::entities::request_check_evaluation::Model>(
                r#"
            SELECT evaluation.*
              FROM scope_request_check_evaluations evaluation
              JOIN scope_requests request
                ON request.id = evaluation.request_id
               AND request.current_check_evaluation_id = evaluation.id
             WHERE request.repo_id = $1
               AND evaluation.tested_oid = $2
               AND evaluation.state = 'started'
               AND jsonb_array_length(evaluation.checks) > 0
               AND request.merged_at_unix IS NULL
               AND request.closed_at_unix IS NULL
            "#,
                [repo_id.into(), commit_oid.into()],
            )
            .await?
            .into_iter()
            .map(super::super::entities::request_check_evaluation::Model::try_into_domain)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_commit_is_watched"))]
    pub async fn github_commit_is_watched(
        &self,
        repo_id: &str,
        commit_oid: &str,
    ) -> Result<bool, PostgresError> {
        self.db
            .pg_one(
                "SELECT EXISTS (
                    SELECT 1
                      FROM scope_request_check_evaluations evaluation
                      JOIN scope_requests request ON request.id = evaluation.request_id
                      JOIN scope_github_connections connection ON connection.repo_id = request.repo_id
                        AND connection.github_repository_id = evaluation.github_repository_id
                     WHERE evaluation.tested_oid = $2 AND request.repo_id = $1
                       AND jsonb_array_length(evaluation.checks) > 0
                 ) AS tested",
                [repo_id.into(), commit_oid.into()],
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("tested commit query returned no row"))?
            .col("tested")
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_check_refresh_candidates"))]
    pub async fn github_check_refresh_candidates(
        &self,
        now_unix: u64,
        limit: u64,
    ) -> Result<Vec<GitHubCheckRefreshCandidate>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_all::<CandidateRow>(
                r#"
            SELECT request.repo_id, connection.github_repository_id, evaluation.request_id,
                   evaluation.head_oid, evaluation.tested_oid
              FROM scope_request_check_evaluations evaluation
              JOIN scope_requests request
                ON request.id = evaluation.request_id
               AND request.current_check_evaluation_id = evaluation.id
              JOIN scope_github_connections connection
                ON connection.repo_id = request.repo_id
               AND connection.status = 'Connected'
               AND connection.github_repository_id = evaluation.github_repository_id
              LEFT JOIN scope_github_check_refreshes refresh
                ON refresh.repo_id = request.repo_id
               AND refresh.github_repository_id = connection.github_repository_id
               AND refresh.commit_oid = evaluation.tested_oid
             WHERE evaluation.state = 'started'
               AND jsonb_array_length(evaluation.checks) > 0
               AND request.merged_at_unix IS NULL
               AND request.closed_at_unix IS NULL
               AND coalesce(refresh.next_read_at_unix, 0) <= $1
             ORDER BY coalesce(refresh.next_read_at_unix, 0), evaluation.request_id
             LIMIT $2
            "#,
                [
                    now_unix.to_i64("GitHub check refresh time")?.into(),
                    limit.to_i64("GitHub check refresh batch size")?.into(),
                ],
            )
            .await?
            .into_iter()
            .map(|row| {
                Ok(GitHubCheckRefreshCandidate {
                    commit: GitHubCheckCommit {
                        repo_id: row.repo_id,
                        github_repository_id: row
                            .github_repository_id
                            .to_u64("GitHub repository id")?,
                        commit_oid: row.tested_oid,
                    },
                    request_id: row.request_id,
                    head_oid: row.head_oid,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_github_check_refresh"))]
    pub async fn claim_github_check_refresh(
        &self,
        commit: &GitHubCheckCommit,
        now_unix: u64,
        next_read_at_unix: u64,
    ) -> Result<bool, PostgresError> {
        let mut values = commit.key_values()?;
        values.extend([
            next_read_at_unix
                .to_i64("GitHub check refresh time")?
                .into(),
            now_unix.to_i64("GitHub check refresh time")?.into(),
        ]);
        Ok(self
            .db
            .pg_one(
                "INSERT INTO scope_github_check_refreshes (repo_id, github_repository_id,
                    commit_oid, next_read_at_unix, started_reads, applied_read)
                 VALUES ($1, $2, $3, $4, 0, 0)
                 ON CONFLICT (repo_id, github_repository_id, commit_oid) DO UPDATE
                    SET next_read_at_unix = EXCLUDED.next_read_at_unix
                  WHERE scope_github_check_refreshes.next_read_at_unix <= $5
                 RETURNING 1 AS claimed",
                values,
            )
            .await?
            .is_some())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "schedule_github_check_refresh"))]
    pub async fn schedule_github_check_refresh(
        &self,
        commit: &GitHubCheckCommit,
        next_read_at_unix: u64,
    ) -> Result<(), PostgresError> {
        let mut values = commit.key_values()?;
        values.push(
            next_read_at_unix
                .to_i64("GitHub check refresh time")?
                .into(),
        );
        self.db
            .pg_run(
                "UPDATE scope_github_check_refreshes SET next_read_at_unix = $4
                  WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3",
                values,
            )
            .await
    }
}

async fn store_commit_check_runs<C: ConnectionTrait>(
    conn: &C,
    commit: &GitHubCheckCommit,
    updated_at_unix: i64,
    runs: &[GitHubCheckRun],
) -> Result<GitHubCheckChanges, PostgresError> {
    let mut last_row_per_run = BTreeMap::new();
    for run in runs
        .iter()
        .filter(|run| run.commit_oid == commit.commit_oid)
    {
        let id = run.github_check_run_id.to_i64("GitHub check run id")?;
        last_row_per_run.insert(
            id,
            serde_json::json!({
                "id": id,
                "name": run.name,
                "status": encode_enum(run.status)?,
                "conclusion": run.conclusion.map(encode_enum).transpose()?,
                "details_url": run.details_url,
                "check_suite_id": run.check_suite_id.to_i64("GitHub check suite id")?,
            }),
        );
    }
    let (ids, rows): (Vec<i64>, Vec<serde_json::Value>) = last_row_per_run.into_iter().unzip();
    let run_count = ids.len();
    let mut values = commit.key_values()?;
    values.push(ids.into());
    let deleted = conn
        .pg_all(
            "DELETE FROM scope_github_check_runs
              WHERE repo_id = $1 AND github_repository_id = $2 AND commit_oid = $3
                AND NOT (github_check_run_id = ANY($4::bigint[]))
             RETURNING name, NULL::text AS previous_name, false AS added",
            values,
        )
        .await?;
    let mut values = commit.key_values()?;
    values.extend([
        updated_at_unix.into(),
        serde_json::Value::Array(rows).into(),
    ]);
    let stored = conn
        .pg_all(
            "INSERT INTO scope_github_check_runs AS stored (github_check_run_id, repo_id,
            github_repository_id, commit_oid, name, status, conclusion, details_url,
            updated_at_unix, check_suite_id)
         SELECT run.id, $1, $2, $3, run.name, run.status, run.conclusion, run.details_url,
                $4, run.check_suite_id
           FROM jsonb_to_recordset($5) AS run(
                id bigint, name text, status text, conclusion text, details_url text,
                check_suite_id bigint
           )
         ON CONFLICT (github_check_run_id) DO UPDATE SET
            repo_id = EXCLUDED.repo_id,
            github_repository_id = EXCLUDED.github_repository_id,
            commit_oid = EXCLUDED.commit_oid, name = EXCLUDED.name,
            status = EXCLUDED.status, conclusion = EXCLUDED.conclusion,
            details_url = EXCLUDED.details_url,
            updated_at_unix = EXCLUDED.updated_at_unix,
            check_suite_id = EXCLUDED.check_suite_id
          WHERE (stored.repo_id, stored.github_repository_id, stored.commit_oid, stored.name,
                 stored.status, stored.conclusion, stored.details_url, stored.check_suite_id)
                IS DISTINCT FROM
                (EXCLUDED.repo_id, EXCLUDED.github_repository_id, EXCLUDED.commit_oid,
                 EXCLUDED.name, EXCLUDED.status, EXCLUDED.conclusion, EXCLUDED.details_url,
                 EXCLUDED.check_suite_id)
         RETURNING stored.name, old.name AS previous_name,
            old.commit_oid IS DISTINCT FROM stored.commit_oid AS added",
            values,
        )
        .await?;
    let mut names = Vec::new();
    let mut added = 0;
    for row in deleted.iter().chain(&stored) {
        names.push(row.col("name")?);
        names.extend(row.col::<Option<String>>("previous_name")?);
        added += usize::from(row.col::<bool>("added")?);
    }
    Ok(GitHubCheckChanges {
        names,
        first_or_no_runs: added == run_count,
    })
}

async fn current_github_evaluations_testing_in_tx<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    commit_oid: &str,
    github_repository_id: u64,
) -> Result<Vec<RequestCheckEvaluation>, PostgresError> {
    conn.pg_model_all::<super::super::entities::request_check_evaluation::Model>(
        r#"
        SELECT evaluation.*
          FROM scope_request_check_evaluations evaluation
          JOIN scope_requests request
            ON request.id = evaluation.request_id
           AND request.current_check_evaluation_id = evaluation.id
         WHERE request.repo_id = $1
           AND evaluation.tested_oid = $2
           AND evaluation.github_repository_id = $3
           AND evaluation.state = 'started'
           AND jsonb_array_length(evaluation.checks) > 0
           AND request.merged_at_unix IS NULL
           AND request.closed_at_unix IS NULL
        "#,
        [
            repo_id.into(),
            commit_oid.into(),
            github_repository_id.to_i64("GitHub repository id")?.into(),
        ],
    )
    .await?
    .into_iter()
    .map(super::super::entities::request_check_evaluation::Model::try_into_domain)
    .collect()
}

pub(in crate::db) async fn latest_github_check_runs<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    github_repository_id: u64,
    commit_oids: &[String],
) -> Result<Vec<GitHubCheckRun>, PostgresError> {
    if commit_oids.is_empty() {
        return Ok(Vec::new());
    }
    conn.pg_all(
        r#"
        SELECT DISTINCT ON (commit_oid, name)
               github_check_run_id, commit_oid, name, status, conclusion,
               details_url, check_suite_id
          FROM scope_github_check_runs
         WHERE repo_id = $1
           AND github_repository_id = $2
           AND commit_oid = ANY($3::text[])
         ORDER BY commit_oid, name, github_check_run_id DESC
        "#,
        vec![
            repo_id.into(),
            github_repository_id.to_i64("GitHub repository id")?.into(),
            commit_oids.to_vec().into(),
        ],
    )
    .await?
    .into_iter()
    .map(|row| {
        let get_text = |column| row.col::<String>(column);
        Ok(GitHubCheckRun {
            commit_oid: get_text("commit_oid")?,
            name: get_text("name")?,
            github_check_run_id: row.u64("github_check_run_id", "GitHub check run id")?,
            status: decode_enum(get_text("status")?)?,
            conclusion: row
                .col::<Option<String>>("conclusion")?
                .map(decode_enum)
                .transpose()?,
            details_url: row.col("details_url")?,
            check_suite_id: row.opt_u64("check_suite_id", "GitHub check suite id")?,
        })
    })
    .collect()
}

#[cfg(test)]
mod tests;
