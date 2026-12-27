use super::super::{
    RepositoryStore, RequestStore, acquire_aggregate_lock, entities::decode_enum,
    github::read_queue::prefixed_columns,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::requests::{
    GitHubBranch, GitHubPush, GitHubPushDestination, GitHubPushNextAttempt, GitHubPushResult,
    GitHubPushState, github_recheck_at,
};
use sea_orm::{ConnectionTrait, FromQueryResult, TransactionTrait};

const SELECT_PUSH: &str = "id, repo_id, ref AS git_ref, target_oid, installation_id, \
    github_repository_id, github_full_name, state, attempts, last_error, updated_at_unix";

const LATER_JOB: &str = "later.repo_id = push.repo_id AND later.ref = push.ref \
    AND later.sequence > push.sequence";

#[derive(FromQueryResult)]
struct PushRow {
    id: String,
    repo_id: String,
    git_ref: String,
    target_oid: Option<String>,
    installation_id: i64,
    github_repository_id: i64,
    github_full_name: String,
    state: String,
    attempts: i32,
    last_error: Option<String>,
    updated_at_unix: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubPushStanding {
    Current,
    Superseded,
    Lost,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_push_standing"))]
    pub async fn github_push_standing(
        &self,
        id: &str,
        claim_token: &str,
    ) -> Result<GitHubPushStanding, PostgresError> {
        let tx = self.db.begin().await?;
        let blocked = blocked_request_push(&tx, id).await?;
        let Some(row) = tx
            .pg_one(
                format!(
                    "SELECT EXISTS (SELECT 1 FROM scope_github_pushes later WHERE {LATER_JOB})
                            AS superseded
                       FROM scope_github_pushes push
                      WHERE push.id = $1 AND push.claim_token = $2 AND push.state = 'running'
                        AND push.lease_until_unix > extract(epoch FROM now())::bigint"
                ),
                [id.into(), claim_token.into()],
            )
            .await?
        else {
            return Ok(GitHubPushStanding::Lost);
        };
        let standing = if row.col::<bool>("superseded")? {
            GitHubPushStanding::Superseded
        } else if blocked {
            GitHubPushStanding::Lost
        } else {
            GitHubPushStanding::Current
        };
        tx.commit().await?;
        Ok(standing)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "drop_superseded_github_push"))]
    pub async fn drop_superseded_github_push(
        &self,
        id: &str,
        claim_token: &str,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                format!(
                    "DELETE FROM scope_github_pushes push
                      WHERE push.id = $1 AND push.claim_token = $2 AND push.state = 'running'
                        AND EXISTS (SELECT 1 FROM scope_github_pushes later WHERE {LATER_JOB})"
                ),
                [id.into(), claim_token.into()],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "drop_stale_github_push"))]
    pub async fn drop_stale_github_push(
        &self,
        id: &str,
        claim_token: &str,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "DELETE FROM scope_github_pushes
                  WHERE id = $1 AND claim_token = $2 AND state = 'running'",
                [id.into(), claim_token.into()],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_github_pushes"))]
    pub async fn claim_due_github_pushes(
        &self,
        claim_token: &str,
        now_unix: u64,
        lease_until_unix: u64,
        limit: u64,
        busy_repositories: &[String],
    ) -> Result<Vec<GitHubPush>, PostgresError> {
        let now = now_unix.to_i64("GitHub push claim time")?;
        let tx = self.db.begin().await?;
        let observed_values = [
            now.into(),
            limit.to_i64("GitHub push batch size")?.into(),
            blocked_stack_statuses()?.into(),
            busy_repositories.to_vec().into(),
        ];
        let selection = due_push_selection(1, 2, 3, "push.repo_id <> ALL($4::text[])", "");
        let observed = tx
            .pg_model_all::<PushRow>(
                format!(
                    "SELECT {} FROM scope_github_pushes push WHERE push.id IN ({selection})",
                    prefixed_columns(SELECT_PUSH, "push.")
                ),
                observed_values,
            )
            .await?;
        let repos = observed
            .iter()
            .map(|push| push.repo_id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let requests = observed
            .iter()
            .filter_map(|push| match push.branch() {
                Ok(GitHubBranch::Request(request_id)) => Some(request_id),
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        for repo in repos {
            lock_repository(&tx, &repo, RepositoryLock::Work).await?;
        }
        for request in requests {
            acquire_aggregate_lock(&tx, "request", &request).await?;
        }
        let ids = observed.into_iter().map(|push| push.id).collect::<Vec<_>>();
        let selection = due_push_selection(
            1,
            4,
            5,
            "push.id IN (SELECT jsonb_array_elements_text($6::jsonb))",
            "FOR UPDATE OF push SKIP LOCKED",
        );
        let sql = format!(
            "WITH due AS ({selection}) UPDATE scope_github_pushes push
            SET state = 'running', lease_until_unix = $2, claim_token = $3,
                attempts = push.attempts + 1, updated_at_unix = greatest($1, push.updated_at_unix)
            FROM due WHERE push.id = due.id RETURNING {}",
            prefixed_columns(SELECT_PUSH, "push.")
        );
        let values = vec![
            now.into(),
            lease_until_unix.to_i64("GitHub push lease")?.into(),
            claim_token.into(),
            limit.to_i64("GitHub push batch size")?.into(),
            blocked_stack_statuses()?.into(),
            serde_json::to_string(&ids)
                .map_err(PostgresError::internal)?
                .into(),
        ];
        let claimed = tx
            .pg_model_all::<PushRow>(sql, values)
            .await?
            .into_iter()
            .map(PushRow::into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(claimed)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_head_delivered_at"))]
    pub async fn github_head_delivered_at(
        &self,
        request_id: &str,
        head_oid: &str,
    ) -> Result<Option<u64>, PostgresError> {
        let tested =
            crate::db::request_checks::evaluation_for_head(self.db.as_ref(), request_id, head_oid)
                .await?
                .filter(|evaluation| !evaluation.tests_check_commit())
                .map_or_else(|| head_oid.to_string(), |evaluation| evaluation.tested_oid);
        Ok(latest_github_push(self.db.as_ref(), request_id)
            .await?
            .and_then(|push| push.delivered_at(&tested)))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_branch_push_pending"))]
    pub async fn github_branch_push_pending(
        &self,
        request_id: &str,
    ) -> Result<bool, PostgresError> {
        Ok(latest_github_push(self.db.as_ref(), request_id)
            .await?
            .is_some_and(|push| push.sends_head()))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "finish_github_push"))]
    pub async fn finish_github_push(
        &self,
        id: &str,
        claim_token: &str,
        result: GitHubPushResult,
        now_unix: u64,
    ) -> Result<Option<GitHubPush>, PostgresError> {
        let now = now_unix.to_i64("GitHub push time")?;
        let (state, next_attempt, uncounted_attempts, last_error) = match result {
            GitHubPushResult::Succeeded => ("succeeded", None, 0, None),
            GitHubPushResult::Failed {
                error,
                next_attempt: Some(GitHubPushNextAttempt::Counted { at_unix }),
            } => ("queued", Some(at_unix), 0, Some(error)),
            GitHubPushResult::Failed {
                error,
                next_attempt: Some(GitHubPushNextAttempt::AfterRateLimit { at_unix }),
            } => ("queued", Some(at_unix), 1, Some(error)),
            GitHubPushResult::Failed {
                error,
                next_attempt: None,
            } => ("failed", None, 0, Some(error)),
        };
        let next_attempt = next_attempt.to_i64("GitHub push retry time")?;
        let tx = self.db.begin().await?;
        if blocked_request_push(&tx, id).await? {
            return Ok(None);
        }
        let Some(push) = tx
            .pg_model_one::<PushRow>(
                format!(
                    "UPDATE scope_github_pushes
                    SET state = $3, lease_until_unix = NULL, claim_token = NULL,
                        next_attempt_at_unix = coalesce($4, next_attempt_at_unix),
                        attempts = attempts - $7,
                        last_error = $5, updated_at_unix = greatest($6, updated_at_unix)
                  WHERE id = $1 AND claim_token = $2 AND state = 'running'
              RETURNING {SELECT_PUSH}"
                ),
                [
                    id.into(),
                    claim_token.into(),
                    state.into(),
                    next_attempt.into(),
                    last_error.into(),
                    now.into(),
                    uncounted_attempts.into(),
                ],
            )
            .await?
            .map(PushRow::into_domain)
            .transpose()?
        else {
            return Ok(None);
        };
        if let (GitHubBranch::Request(request_id), Some(target_oid), GitHubPushState::Succeeded) =
            (&push.branch, &push.target_oid, push.state)
        {
            super::pull_requests::fence_carrier_job(&tx, request_id).await?;
            super::pull_requests::queue_carrier_for_pushed_head(
                &tx, request_id, target_oid, now_unix,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(Some(push))
    }
}

pub(in crate::db) async fn queue_github_push(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    branch: &GitHubBranch,
    target_oid: Option<&str>,
    destination: &GitHubPushDestination,
    now_unix: u64,
) -> Result<Option<String>, PostgresError> {
    if target_oid.is_none() && !branch.owned_by_scope() {
        return Err(PostgresError::internal_message(format!(
            "Scope does not delete {} on GitHub",
            branch.name()
        )));
    }
    if super::main_syncs::imports_once(conn, repo_id).await? {
        return Ok(None);
    }
    let git_ref = branch.git_ref();
    let request_id = match branch {
        GitHubBranch::Request(request_id) => Some(request_id.clone()),
        GitHubBranch::Main => None,
    };
    acquire_github_push_lock(conn, repo_id, branch).await?;
    let now = now_unix.to_i64("GitHub push time")?;
    let sequence = conn
        .pg_one(
            "SELECT coalesce(max(sequence), 0) + 1 AS sequence
               FROM scope_github_pushes WHERE repo_id = $1 AND ref = $2",
            [repo_id.into(), git_ref.clone().into()],
        )
        .await?
        .ok_or_else(|| {
            PostgresError::internal_message("GitHub push sequence query returned no row")
        })?
        .col::<i64>("sequence")?;
    conn.pg_exec(
        "DELETE FROM scope_github_pushes
          WHERE repo_id = $1 AND ref = $2
            AND (state <> 'running' OR lease_until_unix <= $3)",
        [repo_id.into(), git_ref.clone().into(), now.into()],
    )
    .await?;
    if let (Some(request_id), Some(_)) = (&request_id, target_oid) {
        super::pull_requests::fence_carrier_job(conn, request_id).await?;
    }
    conn.pg_one(
        "INSERT INTO scope_github_pushes (id, repo_id, request_id, ref, sequence,
            installation_id, github_repository_id, github_full_name, target_oid, kind,
            state, attempts, next_attempt_at_unix, created_at_unix, updated_at_unix)
         VALUES ('github_push_' || replace(gen_random_uuid()::text, '-', ''), $1, $2, $3, $4,
            $5, $6, $7, $8, $9, 'queued', 0, $10, $10, $10)
         RETURNING id",
        [
            repo_id.into(),
            request_id.into(),
            git_ref.into(),
            sequence.into(),
            destination
                .installation_id
                .to_i64("GitHub installation id")?
                .into(),
            destination
                .github_repository_id
                .to_i64("GitHub repository id")?
                .into(),
            destination.github_full_name.clone().into(),
            target_oid.map(str::to_string).into(),
            if target_oid.is_some() {
                "push"
            } else {
                "delete"
            }
            .into(),
            now.into(),
        ],
    )
    .await?
    .ok_or_else(|| PostgresError::internal_message("GitHub push insert returned no row"))?
    .col("id")
    .map(Some)
}

#[cfg(test)]
pub(in crate::db) async fn queue_github_push_for_tests(
    db: &sea_orm::DatabaseConnection,
    repo_id: &str,
    branch: &GitHubBranch,
    target_oid: Option<&str>,
    destination: &GitHubPushDestination,
    now_unix: u64,
) -> Result<String, PostgresError> {
    crate::db::locks::in_transaction(db, async |tx| {
        queue_github_push(tx, repo_id, branch, target_oid, destination, now_unix)
            .await
            .map(Option::unwrap)
    })
    .await
}

pub(in crate::db) async fn acquire_github_push_lock(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    branch: &GitHubBranch,
) -> Result<(), PostgresError> {
    acquire_aggregate_lock(
        conn,
        "github-push",
        &format!("{repo_id}:{}", branch.git_ref()),
    )
    .await
}

pub(in crate::db) async fn queue_github_branch_deletion(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    request_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    queue_pushed_branch_deletion(
        conn,
        repo_id,
        &GitHubBranch::Request(request_id.to_string()),
        now_unix,
    )
    .await
}

pub(in crate::db) async fn queue_pushed_branch_deletion(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    branch: &GitHubBranch,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let Some(latest) = conn
        .pg_model_one::<PushRow>(
            format!(
                "SELECT {SELECT_PUSH} FROM scope_github_pushes
              WHERE repo_id = $1 AND ref = $2
              ORDER BY sequence DESC
              LIMIT 1"
            ),
            [repo_id.into(), branch.git_ref().into()],
        )
        .await?
    else {
        return Ok(());
    };
    let latest = latest.into_domain()?;
    let deletion_pending_or_done =
        latest.target_oid.is_none() && latest.state != GitHubPushState::Failed;
    if deletion_pending_or_done {
        return Ok(());
    }
    queue_github_push(conn, repo_id, branch, None, &latest.destination, now_unix).await?;
    Ok(())
}

pub(in crate::db) async fn queue_github_branch_deletions_for_repository(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let pushed = conn
        .pg_model_all::<PushRow>(
            format!(
                "SELECT {SELECT_PUSH} FROM (
                SELECT DISTINCT ON (ref) *
                  FROM scope_github_pushes
                 WHERE repo_id = $1
                 ORDER BY ref, sequence DESC
             ) latest
             WHERE kind = 'push'"
            ),
            [repo_id.into()],
        )
        .await?;
    for push in pushed {
        let push = push.into_domain()?;
        if !push.branch.owned_by_scope() {
            continue;
        }
        queue_github_push(
            conn,
            repo_id,
            &push.branch,
            None,
            &push.destination,
            now_unix,
        )
        .await?;
    }
    Ok(())
}

pub(in crate::db) async fn queue_main_publication(
    conn: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    main_oid: &str,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let Some(destination) = super::connections::repository_github_connection(conn, repo_id)
        .await?
        .as_ref()
        .and_then(GitHubPushDestination::for_main_publication)
    else {
        return Ok(false);
    };
    let queued = queue_github_push(
        conn,
        repo_id,
        &GitHubBranch::Main,
        Some(main_oid),
        &destination,
        now_unix,
    )
    .await?;
    Ok(queued.is_some())
}

pub(in crate::db) async fn queue_current_main_publication(
    tx: &sea_orm::DatabaseTransaction,
    repo_id: &str,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    crate::db::native_vcs::advance_main(tx, repo_id, now_unix).await
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "latest_github_main_push"))]
    pub async fn latest_github_main_push(
        &self,
        repo_id: &str,
    ) -> Result<Option<GitHubPush>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_one::<PushRow>(
                format!(
                    "SELECT {SELECT_PUSH} FROM scope_github_pushes
                  WHERE repo_id = $1 AND ref = $2
                  ORDER BY sequence DESC
                  LIMIT 1"
                ),
                [repo_id.into(), GitHubBranch::Main.git_ref().into()],
            )
            .await?
            .map(PushRow::into_domain)
            .transpose()
    }
}

impl PushRow {
    fn branch(&self) -> Result<GitHubBranch, PostgresError> {
        self.git_ref
            .strip_prefix("refs/heads/")
            .and_then(GitHubBranch::parse)
            .ok_or_else(|| {
                PostgresError::internal_message(format!(
                    "GitHub push names an unknown ref {}",
                    self.git_ref
                ))
            })
    }

    fn into_domain(self) -> Result<GitHubPush, PostgresError> {
        let branch = self.branch()?;
        Ok(GitHubPush {
            id: self.id,
            repo_id: self.repo_id,
            branch,
            target_oid: self.target_oid,
            destination: GitHubPushDestination {
                installation_id: self.installation_id.to_u64("GitHub installation id")?,
                github_repository_id: self.github_repository_id.to_u64("GitHub repository id")?,
                github_full_name: self.github_full_name,
            },
            state: decode_enum(self.state)?,
            attempts: self.attempts.to_u32("GitHub push attempts")?,
            last_error: self.last_error,
            updated_at_unix: self.updated_at_unix.to_u64("GitHub push time")?,
        })
    }
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "defer_github_branch_deletion"))]
    pub async fn defer_github_branch_deletion(
        &self,
        id: &str,
        claim_token: &str,
        reason: &str,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        let Some(claimed) = tx
            .pg_one(
                "SELECT created_at_unix FROM scope_github_pushes
                  WHERE id = $1 AND claim_token = $2 AND state = 'running' AND kind = 'delete'
                    FOR UPDATE",
                [id.into(), claim_token.into()],
            )
            .await?
        else {
            return Ok(());
        };
        let queued_at_unix = claimed.u64("created_at_unix", "GitHub push queue time")?;
        let recheck_at_unix = github_recheck_at(queued_at_unix, now_unix);
        tx.pg_exec(
            "UPDATE scope_github_pushes
                SET state = 'queued', lease_until_unix = NULL, claim_token = NULL,
                    attempts = attempts - 1, next_attempt_at_unix = $2, last_error = $3,
                    updated_at_unix = greatest($4, updated_at_unix)
              WHERE id = $1",
            [
                id.into(),
                recheck_at_unix.to_i64("GitHub push recheck time")?.into(),
                reason.into(),
                now_unix.to_i64("GitHub push time")?.into(),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

mod published_merges;
#[cfg(test)]
mod tests;

pub(in crate::db) async fn latest_github_push<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<GitHubPush>, PostgresError> {
    conn.pg_model_one::<PushRow>(
        format!(
            "SELECT {SELECT_PUSH} FROM scope_github_pushes
                  WHERE request_id = $1
                  ORDER BY sequence DESC
                  LIMIT 1"
        ),
        [request_id.into()],
    )
    .await?
    .map(PushRow::into_domain)
    .transpose()
}

fn blocked_stack_statuses() -> Result<String, PostgresError> {
    use scope_domain::requests::RequestStackStatus;
    let statuses = RequestStackStatus::ALL
        .iter()
        .copied()
        .filter(|status| status.requires_restack())
        .map(super::super::entities::encode_enum)
        .collect::<Result<Vec<_>, _>>()?;
    serde_json::to_string(&statuses).map_err(PostgresError::internal)
}

async fn blocked_request_push(
    tx: &sea_orm::DatabaseTransaction,
    id: &str,
) -> Result<bool, PostgresError> {
    let Some(row) = tx
        .pg_one(
            "SELECT repo_id, request_id, target_oid FROM scope_github_pushes WHERE id = $1",
            [id.into()],
        )
        .await?
    else {
        return Ok(false);
    };
    let repo_id = row.col::<String>("repo_id")?;
    lock_repository(tx, &repo_id, RepositoryLock::Work).await?;
    let target = row.col::<Option<String>>("target_oid")?;
    let request_id = row.col::<Option<String>>("request_id")?;
    let Some(request_id) = request_id.filter(|_| target.is_some()) else {
        return Ok(false);
    };
    acquire_aggregate_lock(tx, "request", &request_id).await?;
    Ok(super::super::request_rows::request_by_id(tx, &request_id)
        .await?
        .and_then(|request| request.change)
        .is_some_and(|change| change.stack_status.requires_restack()))
}

fn due_push_selection(now: u8, limit: u8, statuses: u8, filter: &str, lock: &str) -> String {
    format!("SELECT push.id FROM scope_github_pushes push
        WHERE ((push.state = 'queued' AND push.next_attempt_at_unix <= ${now})
            OR (push.state = 'running' AND push.lease_until_unix <= ${now}))
        AND (push.target_oid IS NULL OR NOT EXISTS (
            SELECT 1 FROM scope_requests request WHERE request.id = push.request_id
            AND request.stack_status IN (SELECT jsonb_array_elements_text(${statuses}::jsonb))))
        AND NOT EXISTS (SELECT 1 FROM scope_github_pushes other
            WHERE other.repo_id = push.repo_id AND other.ref = push.ref AND other.id <> push.id
            AND ((other.state = 'running' AND other.lease_until_unix > ${now})
                OR (other.state IN ('queued', 'running') AND other.sequence > push.sequence)))
        AND {filter} ORDER BY push.next_attempt_at_unix, push.created_at_unix, push.id LIMIT ${limit} {lock}")
}
