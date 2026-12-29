use super::super::{
    RepositoryStore, RequestStore, acquire_aggregate_lock,
    entities::{self, decode_enum},
    generated_ids::{GeneratedIdKind, generate_id},
    github::connections::repository_github_connection,
    github::import_queue::GitHubImportQueue,
    github::read_queue::GitHubJobOutcome,
    repository_access::repository_access,
    request_asks::next_ask_number,
    request_discussion_actors::save_github_accounts,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::sql::{IntColExt, PgConnExt, RowExt};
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
use sea_orm::{ConnectionTrait, EntityTrait, FromQueryResult, IntoActiveModel, TransactionTrait};
use std::collections::BTreeMap;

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
pub struct GitHubIssueToImport {
    pub issue: GitHubIssue,
    pub comments: Vec<GitHubIssueComment>,
    pub request_id: String,
    pub started_event_id: String,
}

#[derive(Clone, Debug)]
pub struct ImportGitHubIssuesCommand {
    pub repo_id: String,
    pub claim_token: String,
    pub issues: Vec<GitHubIssueToImport>,
    pub now_unix: u64,
    pub lease_until_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedGitHubIssue {
    pub number: u64,
    pub reason: String,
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
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "import_github_issues"))]
    pub async fn import_github_issues(
        &self,
        command: ImportGitHubIssuesCommand,
    ) -> Result<Option<Vec<SkippedGitHubIssue>>, PostgresError> {
        let repo_id = command.repo_id.as_str();
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id, RepositoryLock::Work).await?;
        acquire_aggregate_lock(&tx, "github-connection", repo_id).await?;
        acquire_aggregate_lock(&tx, "request-start", repo_id).await?;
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
        let wanted = command.issues.iter().map(|wanted| wanted.issue.number);
        let mut imported = imported_issues(&tx, repo_id, &wanted.collect::<Vec<_>>()).await?;
        let mut ask_number = next_ask_number(&tx, repo_id).await?;
        let mut accounts = Vec::new();
        let mut requests = Vec::new();
        let mut events = Vec::new();
        let mut discussions = Vec::new();
        let mut skipped = Vec::new();
        for wanted in command.issues {
            let number = wanted.issue.number;
            let request_ask_number = imported.get(&number).copied();
            let discussion_ids = (0..wanted.comments.len())
                .map(|_| generate_id(GeneratedIdKind::RequestDiscussion))
                .collect::<Result<_, _>>()?;
            let result = import_github_issue(
                OpenRequestFromAskFacts {
                    request_id_exists: false,
                    github_issue_has_request: request_ask_number.is_some(),
                },
                wanted.issue,
                wanted.comments,
                ImportGitHubIssueInput {
                    request_id: wanted.request_id,
                    repo_id: repo_id.to_string(),
                    view: import.view.clone(),
                    ask_number,
                    started_event_id: wanted.started_event_id,
                    discussion_ids,
                    now_unix: command.now_unix,
                },
                &repo.views,
            )?;
            import.record(result.step(), request_ask_number.flatten());
            match result {
                GitHubIssueImportResult::Imported(issue) => {
                    imported.insert(number, Some(ask_number));
                    ask_number += 1;
                    requests.push(
                        entities::request::Model::from_domain(&issue.request, &repo.views)?
                            .into_active_model(),
                    );
                    events.push(
                        entities::request_event::Model::from_domain(&issue.started)?
                            .into_active_model(),
                    );
                    for discussion in &issue.discussions {
                        discussions.push(
                            entities::request_discussion::Model::from_domain(discussion)?
                                .into_active_model(),
                        );
                    }
                    accounts.extend(issue.accounts);
                }
                GitHubIssueImportResult::AlreadyImported => {}
                GitHubIssueImportResult::Skipped { reason } => {
                    skipped.push(SkippedGitHubIssue { number, reason });
                }
            }
        }
        save_github_accounts(&tx, &accounts, command.now_unix).await?;
        if !requests.is_empty() {
            entities::request::Entity::insert_many(requests)
                .exec_without_returning(&tx)
                .await?;
            entities::request_event::Entity::insert_many(events)
                .exec_without_returning(&tx)
                .await?;
        }
        if !discussions.is_empty() {
            entities::request_discussion::Entity::insert_many(discussions)
                .exec_without_returning(&tx)
                .await?;
        }
        save_progress(&tx, repo_id, &import.progress, command.lease_until_unix).await?;
        tx.commit().await?;
        Ok(Some(skipped))
    }
}

async fn imported_issues<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    issue_numbers: &[u64],
) -> Result<BTreeMap<u64, Option<u64>>, PostgresError> {
    let issue_numbers = issue_numbers
        .iter()
        .map(|number| number.to_i64("GitHub issue number"))
        .collect::<Result<Vec<_>, _>>()?;
    conn.pg_all(
        "SELECT github_issue_number, ask_number FROM scope_requests
          WHERE repo_id = $1 AND github_issue_number = ANY($2::bigint[])",
        [repo_id.into(), issue_numbers.into()],
    )
    .await?
    .iter()
    .map(|row| {
        Ok((
            row.col::<i64>("github_issue_number")?
                .to_u64("GitHub issue number")?,
            row.col::<Option<i64>>("ask_number")?.to_u64("ask number")?,
        ))
    })
    .collect()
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
