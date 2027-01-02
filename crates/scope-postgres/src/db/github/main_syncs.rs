use super::super::{
    RepositoryStore, acquire_aggregate_lock,
    entities::decode_enum,
    git_push_reads::git_push_state_for_id,
    github::{
        connections::locked_repository_github_connection, import_queue::GitHubImportQueue,
        pushes::queue_current_main_publication, read_queue::GitHubJobOutcome,
    },
    locks::{RepositoryLock, lock_repository},
};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::error::PostgresError;
use scope_domain::{
    github::{
        connection::{GitHubConnection, set_github_main_publication},
        main_sync::{GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE, GitHubMainSync},
    },
    repository::{
        RepoLifecycleState, RepositoryIncarnation,
        access::{MainPushMode, RepositoryAccess, RepositoryAccessContext},
    },
    views::Views,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, FromQueryResult, TransactionTrait};

const MAIN_SYNCS: GitHubImportQueue = GitHubImportQueue {
    table: "scope_github_main_syncs",
    columns: "repo_id, github_repository_id, enabled_by_user_id, state, attempts, last_error, \
        finished_at_unix, ends_after_import, preserve_agent_tools",
    label: "GitHub main sync",
};

const REQUEUE: &str = "UPDATE scope_github_main_syncs
        SET run_again = state = 'running',
            attempts = CASE WHEN state IN ('succeeded', 'failed') THEN 0 ELSE attempts END,
            next_attempt_at_unix = CASE WHEN state IN ('succeeded', 'failed') THEN $1
                                        ELSE next_attempt_at_unix END,
            queued_at_unix = CASE WHEN state = 'running' THEN queued_at_unix ELSE $1 END,
            finished_at_unix = NULL,
            state = CASE WHEN state = 'running' THEN state ELSE 'queued' END";

#[derive(FromQueryResult)]
struct SyncRow {
    repo_id: String,
    github_repository_id: i64,
    enabled_by_user_id: String,
    state: String,
    attempts: i32,
    last_error: Option<String>,
    finished_at_unix: Option<i64>,
    ends_after_import: bool,
    preserve_agent_tools: bool,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "set_github_main_sync"))]
    pub async fn set_github_main_sync(
        &self,
        repo_id: &str,
        user_id: &str,
        (enabled, tools): (bool, Option<bool>),
        now_unix: u64,
    ) -> Result<RepositoryIncarnation, PostgresError> {
        let (tx, context) = self
            .begin_github_change_under(
                RepositoryLock::MainRead,
                repo_id,
                user_id,
                &["github-connection"],
            )
            .await?;
        let current = locked_repository_github_connection(&tx, repo_id).await?;
        let importing_once = imports_once(&tx, repo_id).await?;
        if tools == Some(true)
            && !(enabled
                && importing_once
                && context.record.owner_user_id == user_id
                && context.record.lifecycle_state == RepoLifecycleState::AwaitingFirstPush
                && current
                    .as_ref()
                    .and_then(|connection| connection.connected_by.as_deref())
                    == Some(user_id))
        {
            return Err(PostgresError::permission_denied(
                "Only the owner can opt in on a one-time import.",
            ));
        }
        let connection = match current {
            Some(connection) if importing_once && enabled => connection,
            current => set_github_main_publication(
                &context.access,
                &context.views,
                current.as_ref(),
                enabled,
            )?,
        };
        if enabled {
            let started_by = (&connection, user_id);
            start(&tx, &context, started_by, importing_once, tools, now_unix).await?;
        } else {
            super::end_one_time_import(&tx, repo_id).await?;
            delete_github_main_sync(&tx, repo_id).await?;
        }
        tx.commit().await?;
        Ok(context.incarnation())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_main_sync"))]
    pub async fn github_main_sync(
        &self,
        repo_id: &str,
    ) -> Result<Option<GitHubMainSync>, PostgresError> {
        MAIN_SYNCS
            .load::<SyncRow>(self.db.as_ref(), repo_id)
            .await?
            .map(SyncRow::into_domain)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_main_conflict_request"))]
    pub async fn github_main_conflict_request(
        &self,
        repo_id: &str,
        github_repository_id: u64,
        git_oid: Option<&str>,
    ) -> Result<Option<String>, PostgresError> {
        self.db
            .pg_one(
                "SELECT request.id FROM scope_github_main_merges merge
                   JOIN scope_requests request ON request.id = merge.request_id
                  WHERE merge.repo_id = $1 AND merge.github_repository_id = $2
                    AND (merge.git_oid = $3 OR (request.closed_at_unix IS NULL
                                                AND request.merged_at_unix IS NULL))
                    AND ($3 IS NOT NULL OR request.pushed_at_unix IS NOT NULL)
                  ORDER BY COALESCE(request.closed_at_unix, request.merged_at_unix) IS NULL DESC,
                           request.created_at_unix DESC
                  LIMIT 1",
                [
                    repo_id.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                    git_oid.into(),
                ],
            )
            .await?
            .map(|row| row.col("id"))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_github_main_sync"))]
    pub async fn request_github_main_sync(
        &self,
        github_repository_id: u64,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        let result = self
            .db
            .pg_exec(
                format!("{REQUEUE} WHERE github_repository_id = $2"),
                [
                    now_unix.to_i64("GitHub main sync time")?.into(),
                    github_repository_id.to_i64("GitHub repository id")?.into(),
                ],
            )
            .await?;
        Ok(result.rows_affected() > 0)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "requeue_idle_github_main_syncs"))]
    pub async fn requeue_idle_github_main_syncs(
        &self,
        (settled_since_unix, paused_since_unix): (u64, u64),
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                format!(
                    "{REQUEUE} WHERE finished_at_unix <= CASE state WHEN 'failed' THEN $3 ELSE $2 END"
                ),
                [
                    now_unix.to_i64("GitHub main sync time")?.into(),
                    settled_since_unix.to_i64("GitHub main sync time")?.into(),
                    paused_since_unix.to_i64("GitHub main sync time")?.into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_github_main_sync"))]
    pub async fn claim_due_github_main_sync(
        &self,
        claim_token: &str,
        now_unix: u64,
        lease_until_unix: u64,
    ) -> Result<Option<GitHubMainSync>, PostgresError> {
        MAIN_SYNCS
            .claim_due::<SyncRow>(self.db.as_ref(), claim_token, now_unix, lease_until_unix, 1)
            .await?
            .pop()
            .map(SyncRow::into_domain)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "finish_github_main_sync"))]
    pub async fn finish_github_main_sync<T>(
        &self,
        repo_id: &str,
        claim_token: &str,
        outcome: &GitHubJobOutcome<T>,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        let finished = MAIN_SYNCS
            .finish(&tx, repo_id, claim_token, outcome, now_unix)
            .await?;
        if finished {
            tx.pg_run(
                format!("{REQUEUE} WHERE repo_id = $2 AND run_again"),
                [
                    now_unix.to_i64("GitHub main sync time")?.into(),
                    repo_id.into(),
                ],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(finished)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "holds_github_main_sync"))]
    pub async fn holds_github_main_sync(
        &self,
        repo_id: &str,
        claim_token: &str,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        lock_claimed_github_main_sync(&tx, repo_id, claim_token).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "bind_github_main_conflict"))]
    pub async fn bind_github_main_conflict(
        &self,
        (repo_id, claim_token): (&str, &str),
        github_repository_id: u64,
        git_oid: &str,
        request_id: &str,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        if !lock_claimed_github_main_sync(&tx, repo_id, claim_token).await? {
            return Ok(false);
        }
        tx.pg_run(
            "DELETE FROM scope_github_main_merges WHERE request_id = $1",
            [request_id.into()],
        )
        .await?;
        tx.pg_run(
            "INSERT INTO scope_github_main_merges
                (repo_id, github_repository_id, git_oid, request_id)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (repo_id, github_repository_id, git_oid) DO UPDATE
                SET request_id = EXCLUDED.request_id, repo_seq = NULL",
            [
                repo_id.into(),
                github_repository_id.to_i64("GitHub repository id")?.into(),
                git_oid.into(),
                request_id.into(),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}

pub(in crate::db) async fn imports_once(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<bool, PostgresError> {
    let sync = MAIN_SYNCS.load::<SyncRow>(tx, repo_id).await?;
    Ok(sync.is_some_and(|sync| sync.ends_after_import))
}

pub(super) async fn start(
    tx: &DatabaseTransaction,
    context: &RepositoryAccessContext,
    (connection, user_id): (&GitHubConnection, &str),
    ends_after_import: bool,
    preserve_agent_tools: Option<bool>,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let repo_id = context.record.id.as_str();
    if !may_push_full_main(
        &context.access,
        context.record.lifecycle_state,
        &context.views,
    ) {
        return Err(PostgresError::permission_denied(
            "Only maintainers who can push to main can keep it in sync with GitHub.",
        ));
    }
    tx.pg_exec(
        "UPDATE scope_github_connections SET publishes_main = $2 WHERE repo_id = $1",
        [repo_id.into(), (!ends_after_import).into()],
    )
    .await?;
    tx.pg_exec(
        "INSERT INTO scope_github_main_syncs (repo_id, github_repository_id,
            enabled_by_user_id, state, attempts, last_error, run_again,
            next_attempt_at_unix, queued_at_unix, ends_after_import, preserve_agent_tools)
         VALUES ($1, $2, $3, 'queued', 0, NULL, FALSE, $4, $4, $5, COALESCE($6, FALSE))
         ON CONFLICT (repo_id) DO UPDATE SET
            github_repository_id = EXCLUDED.github_repository_id,
            enabled_by_user_id = EXCLUDED.enabled_by_user_id, state = EXCLUDED.state,
            attempts = EXCLUDED.attempts, last_error = EXCLUDED.last_error,
            run_again = EXCLUDED.run_again,
            next_attempt_at_unix = EXCLUDED.next_attempt_at_unix,
            lease_until_unix = NULL, claim_token = NULL,
            queued_at_unix = EXCLUDED.queued_at_unix, finished_at_unix = NULL,
            ends_after_import = EXCLUDED.ends_after_import,
            preserve_agent_tools = COALESCE($6, scope_github_main_syncs.preserve_agent_tools)
                AND scope_github_main_syncs.ends_after_import AND EXCLUDED.ends_after_import
                AND scope_github_main_syncs.enabled_by_user_id = EXCLUDED.enabled_by_user_id
                AND scope_github_main_syncs.github_repository_id = EXCLUDED.github_repository_id",
        [
            repo_id.into(),
            connection
                .github_repository_id
                .to_i64("GitHub repository id")?
                .into(),
            user_id.into(),
            now_unix.to_i64("GitHub main sync time")?.into(),
            ends_after_import.into(),
            preserve_agent_tools.into(),
        ],
    )
    .await?;
    queue_current_main_publication(tx, repo_id, now_unix).await?;
    Ok(())
}

fn may_push_full_main(
    access: &RepositoryAccess,
    lifecycle_state: RepoLifecycleState,
    views: &Views,
) -> bool {
    matches!(
        access.main_push_mode(lifecycle_state, views),
        MainPushMode::FirstPush | MainPushMode::Ready
    )
}

pub(in crate::db) async fn lock_claimed_github_main_sync(
    tx: &DatabaseTransaction,
    repo_id: &str,
    claim_token: &str,
) -> Result<bool, PostgresError> {
    lock_repository(tx, repo_id, RepositoryLock::Work).await?;
    acquire_aggregate_lock(tx, "github-connection", repo_id).await?;
    tx.pg_one(
        "SELECT repo_id FROM scope_github_connections WHERE repo_id = $1 FOR SHARE",
        [repo_id.into()],
    )
    .await?;
    let Some(sync) = MAIN_SYNCS
        .lock_claimed::<SyncRow>(tx, repo_id, claim_token)
        .await?
    else {
        return Ok(false);
    };
    let may_push = git_push_state_for_id(tx, repo_id, &sync.enabled_by_user_id)
        .await?
        .is_some_and(|state| {
            may_push_full_main(
                &state.access,
                state.lifecycle_state,
                state.repo_config.views(),
            )
        });
    if !may_push {
        return Err(PostgresError::permission_denied(
            GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE,
        ));
    }
    Ok(true)
}

pub(in crate::db) async fn delete_github_main_sync<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError> {
    MAIN_SYNCS.delete(conn, repo_id).await
}

impl SyncRow {
    fn into_domain(self) -> Result<GitHubMainSync, PostgresError> {
        Ok(GitHubMainSync {
            repository_id: self.repo_id,
            github_repository_id: self.github_repository_id.to_u64("GitHub repository id")?,
            enabled_by: self.enabled_by_user_id,
            state: decode_enum(self.state)?,
            attempts: self.attempts.to_u32("GitHub main sync attempts")?,
            last_error: self.last_error,
            finished_at_unix: self
                .finished_at_unix
                .to_u64("GitHub main sync finish time")?,
            ends_after_import: self.ends_after_import,
            preserve_agent_tools: self.preserve_agent_tools,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::db::{
        MetadataStore, TestDatabaseTarget,
        sql::PgConnExt,
        test_support::{ready_repository, test_user},
    };

    #[tokio::test]
    async fn one_claim_leaves_the_other_repositories_due() {
        let target = TestDatabaseTarget::required().unwrap();
        let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
        let owner = test_user("user_owner", "owner");
        let repositories = store.repositories();
        for name in ["first", "second", "third"] {
            let repository = ready_repository(&owner, name, &format!("repoi_{name}"));
            repositories
                .replace_repository_for_tests(repository)
                .await
                .unwrap();
            let due = "INSERT INTO scope_github_main_syncs (repo_id, github_repository_id,
                    enabled_by_user_id, state, attempts, run_again, next_attempt_at_unix,
                    queued_at_unix)
                 VALUES ($1, 42, 'user_owner', 'queued', 0, FALSE, 1, 1)";
            let repo_id = format!("owner/{name}");
            store.db.pg_run(due, [repo_id.into()]).await.unwrap();
            if name == "first" {
                let statistics = "ANALYZE scope_github_main_syncs";
                store.db.pg_run(statistics, []).await.unwrap();
            }
        }

        let mut claimed = Vec::new();
        while let Some(sync) = repositories
            .claim_due_github_main_sync("claim", 1, 100)
            .await
            .unwrap()
        {
            claimed.push(sync.repository_id);
        }
        assert_eq!(claimed, ["owner/first", "owner/second", "owner/third"]);
    }
}
