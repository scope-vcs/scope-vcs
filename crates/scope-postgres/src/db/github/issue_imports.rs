use super::super::{
    RepositoryStore, RequestStore, acquire_aggregate_lock,
    entities::decode_enum,
    generated_ids::{GeneratedIdKind, generate_id},
    github::connections::repository_github_connection,
    github::import_queue::GitHubImportQueue,
    github::read_queue::GitHubJobOutcome,
    repository_access::repository_access,
    request_asks::next_ask_number,
    request_discussion_actors::save_github_accounts,
    request_discussion_rows::insert_discussion,
    request_rows::{
        insert_request_event_row, insert_request_row, request_by_github_issue_number, request_by_id,
    },
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::{
    github::issue_import::{
        GitHubIssueImport, GitHubIssueImportProgress, start_github_issue_import,
    },
    repository::RepositoryIncarnation,
    requests::{
        GitHubIssue, GitHubIssueComment, GitHubIssueImportResult, ImportGitHubIssueInput,
        OpenRequestFromAskFacts, import_github_issue,
    },
    views::ViewId,
};
use sea_orm::{ConnectionTrait, FromQueryResult, TransactionTrait};

const ISSUE_IMPORTS: GitHubImportQueue = GitHubImportQueue {
    table: "scope_github_issue_imports",
    columns: "repo_id, github_repository_id, view_id, state, attempts, imported_count, \
        already_imported_count, skipped_count, first_ask_number, last_error, queued_at_unix, \
        finished_at_unix",
    label: "GitHub issue import",
};

#[derive(FromQueryResult)]
struct ImportRow {
    repo_id: String,
    github_repository_id: i64,
    view_id: String,
    state: String,
    attempts: i32,
    imported_count: i32,
    already_imported_count: i32,
    skipped_count: i32,
    first_ask_number: i64,
    last_error: Option<String>,
    queued_at_unix: i64,
    finished_at_unix: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ImportGitHubIssueCommand {
    pub repo_id: String,
    pub claim_token: String,
    pub issue: GitHubIssue,
    pub comments: Vec<GitHubIssueComment>,
    pub request_id: String,
    pub started_event_id: String,
    pub now_unix: u64,
    pub lease_until_unix: u64,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_github_issue_import"))]
    pub async fn start_github_issue_import(
        &self,
        repo_id: &str,
        user_id: &str,
        view: ViewId,
        now_unix: u64,
    ) -> Result<(GitHubIssueImport, RepositoryIncarnation), PostgresError> {
        let (tx, context) = self
            .begin_github_change(
                repo_id,
                user_id,
                &["github-connection", "github-issue-import"],
            )
            .await?;
        let connection = repository_github_connection(&tx, repo_id).await?;
        let current = load_import(&tx, repo_id).await?;
        let import = start_github_issue_import(
            &context.access,
            &context.views,
            connection.as_ref(),
            current.as_ref(),
            view,
            next_ask_number(&tx, repo_id).await?,
            now_unix,
        )?;
        tx.pg_exec(
            "INSERT INTO scope_github_issue_imports (repo_id, github_repository_id, view_id,
                state, attempts, imported_count, already_imported_count, skipped_count,
                first_ask_number, last_error, next_attempt_at_unix, lease_until_unix,
                claim_token, queued_at_unix, finished_at_unix)
             VALUES ($1, $2, $3, 'queued', 0, 0, 0, 0, $5, NULL, $4, NULL, NULL, $4, NULL)
             ON CONFLICT (repo_id) DO UPDATE SET
                github_repository_id = EXCLUDED.github_repository_id,
                view_id = EXCLUDED.view_id, state = EXCLUDED.state,
                attempts = EXCLUDED.attempts, imported_count = EXCLUDED.imported_count,
                already_imported_count = EXCLUDED.already_imported_count,
                skipped_count = EXCLUDED.skipped_count,
                first_ask_number = EXCLUDED.first_ask_number,
                last_error = EXCLUDED.last_error,
                next_attempt_at_unix = EXCLUDED.next_attempt_at_unix,
                lease_until_unix = EXCLUDED.lease_until_unix,
                claim_token = EXCLUDED.claim_token, queued_at_unix = EXCLUDED.queued_at_unix,
                finished_at_unix = EXCLUDED.finished_at_unix",
            [
                import.repository_id.clone().into(),
                import
                    .github_repository_id
                    .to_i64("GitHub repository id")?
                    .into(),
                import.view.as_str().into(),
                import
                    .queued_at_unix
                    .to_i64("GitHub issue import time")?
                    .into(),
                import.first_ask_number.to_i64("ask number")?.into(),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok((import, context.incarnation()))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "github_issue_import"))]
    pub async fn github_issue_import(
        &self,
        repo_id: &str,
    ) -> Result<Option<GitHubIssueImport>, PostgresError> {
        load_import(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_github_issue_imports"))]
    pub async fn claim_due_github_issue_imports(
        &self,
        claim_token: &str,
        now_unix: u64,
        lease_until_unix: u64,
        limit: u64,
    ) -> Result<Vec<GitHubIssueImport>, PostgresError> {
        ISSUE_IMPORTS
            .claim_due::<ImportRow>(
                self.db.as_ref(),
                claim_token,
                now_unix,
                lease_until_unix,
                limit,
            )
            .await?
            .into_iter()
            .map(ImportRow::into_domain)
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "renew_github_issue_import_lease"))]
    pub async fn renew_github_issue_import_lease(
        &self,
        repo_id: &str,
        claim_token: &str,
        lease_until_unix: u64,
    ) -> Result<bool, PostgresError> {
        ISSUE_IMPORTS
            .renew_lease(self.db.as_ref(), repo_id, claim_token, lease_until_unix)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "restart_github_issue_import_reading"))]
    pub async fn restart_github_issue_import_reading(
        &self,
        repo_id: &str,
        claim_token: &str,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        let Some(import) = ISSUE_IMPORTS
            .lock_claimed::<ImportRow>(&tx, repo_id, claim_token)
            .await?
        else {
            return Ok(false);
        };
        let mut progress = import.into_domain()?.progress;
        progress.restart_reading();
        save_progress(&tx, repo_id, &progress, 0).await?;
        tx.commit().await?;
        Ok(true)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "finish_github_issue_import"))]
    pub async fn finish_github_issue_import(
        &self,
        repo_id: &str,
        claim_token: &str,
        outcome: GitHubJobOutcome,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        ISSUE_IMPORTS
            .finish(self.db.as_ref(), repo_id, claim_token, &outcome, now_unix)
            .await
    }
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "import_github_issue"))]
    pub async fn import_github_issue(
        &self,
        command: ImportGitHubIssueCommand,
    ) -> Result<Option<GitHubIssueImportResult>, PostgresError> {
        let repo_id = command.repo_id.as_str();
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
        acquire_aggregate_lock(&tx, "github-connection", repo_id).await?;
        acquire_aggregate_lock(&tx, "request-start", repo_id).await?;
        acquire_aggregate_lock(&tx, "request", &command.request_id).await?;
        let Some(import) = ISSUE_IMPORTS
            .lock_claimed::<ImportRow>(&tx, repo_id, &command.claim_token)
            .await?
        else {
            return Ok(None);
        };
        let mut import = import.into_domain()?;
        let repo = repository_access(&tx, repo_id, None)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let request_ask_number = request_by_github_issue_number(&tx, repo_id, command.issue.number)
            .await?
            .map(|request| request.ask.map(|ask| ask.number));
        let facts = OpenRequestFromAskFacts {
            request_id_exists: request_by_id(&tx, &command.request_id).await?.is_some(),
            github_issue_has_request: request_ask_number.is_some(),
        };
        let discussion_ids = (0..command.comments.len())
            .map(|_| generate_id(GeneratedIdKind::RequestDiscussion))
            .collect::<Result<_, _>>()?;
        let result = import_github_issue(
            facts,
            command.issue,
            command.comments,
            ImportGitHubIssueInput {
                request_id: command.request_id,
                repo_id: command.repo_id.clone(),
                view: import.view.clone(),
                ask_number: next_ask_number(&tx, repo_id).await?,
                started_event_id: command.started_event_id,
                discussion_ids,
                now_unix: command.now_unix,
            },
            &repo.views,
        )?;
        if let GitHubIssueImportResult::Imported(imported) = &result {
            save_github_accounts(&tx, &imported.accounts, command.now_unix).await?;
            insert_request_row(&tx, &imported.request, &repo.views).await?;
            insert_request_event_row(&tx, &imported.started).await?;
            for discussion in &imported.discussions {
                insert_discussion(&tx, discussion).await?;
            }
        }
        import.record(result.step(), request_ask_number.flatten());
        save_progress(&tx, repo_id, &import.progress, command.lease_until_unix).await?;
        tx.commit().await?;
        Ok(Some(result))
    }
}

pub(in crate::db) async fn delete_github_issue_import<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError> {
    ISSUE_IMPORTS.delete(conn, repo_id).await
}

async fn save_progress<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    progress: &GitHubIssueImportProgress,
    lease_until_unix: u64,
) -> Result<(), PostgresError> {
    let lease = lease_until_unix.to_i64("GitHub issue import lease")?;
    conn.pg_run(
        "UPDATE scope_github_issue_imports
            SET imported_count = $2, already_imported_count = $3, skipped_count = $4,
                lease_until_unix = greatest(lease_until_unix, $5),
                next_attempt_at_unix = greatest(next_attempt_at_unix, $5)
          WHERE repo_id = $1",
        [
            repo_id.into(),
            progress
                .imported_count
                .to_i32("GitHub issue import count")?
                .into(),
            progress
                .already_imported_count
                .to_i32("GitHub issue import count")?
                .into(),
            progress
                .skipped_count
                .to_i32("GitHub issue import count")?
                .into(),
            lease.into(),
        ],
    )
    .await
}

async fn load_import<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Option<GitHubIssueImport>, PostgresError> {
    ISSUE_IMPORTS
        .load::<ImportRow>(conn, repo_id)
        .await?
        .map(ImportRow::into_domain)
        .transpose()
}

impl ImportRow {
    fn into_domain(self) -> Result<GitHubIssueImport, PostgresError> {
        Ok(GitHubIssueImport {
            repository_id: self.repo_id,
            github_repository_id: self.github_repository_id.to_u64("GitHub repository id")?,
            view: ViewId::parse(&self.view_id)?,
            state: decode_enum(self.state)?,
            attempts: self.attempts.to_u32("GitHub issue import attempts")?,
            first_ask_number: self.first_ask_number.to_u64("ask number")?,
            progress: GitHubIssueImportProgress {
                imported_count: self.imported_count.to_u32("GitHub issue import count")?,
                already_imported_count: self
                    .already_imported_count
                    .to_u32("GitHub issue import count")?,
                skipped_count: self.skipped_count.to_u32("GitHub issue import count")?,
            },
            last_error: self.last_error,
            queued_at_unix: self.queued_at_unix.to_u64("GitHub issue import time")?,
            finished_at_unix: self.finished_at_unix.to_u64("GitHub issue import end")?,
        })
    }
}
