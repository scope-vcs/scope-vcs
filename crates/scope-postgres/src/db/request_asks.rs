use super::{
    RequestStore, RequestTransaction, acquire_aggregate_lock, entities,
    integer_columns::i64_to_u64,
    repository_access::repository_access,
    request_discussion_actors::{github_accounts_by_ids, save_github_accounts},
    request_rows::{
        insert_request_event_row, insert_request_row, request_by_github_issue_number, request_by_id,
    },
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::error::PostgresError;
use scope_domain::{
    github::account::GitHubAccount,
    requests::{
        OpenNativeAskFacts, OpenNativeAskInput, OpenRequestFromAskFacts, OpenRequestFromAskInput,
        Request, RequestAskOrigin, StartRequestMutation, open_native_ask_request,
        open_request_from_ask, request_actor_role,
    },
    views::ViewId,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, PaginatorTrait, QueryFilter,
    Statement, TransactionTrait,
};

#[derive(Clone, Debug)]
pub struct OpenRequestFromAskCommand {
    pub input: OpenRequestFromAskInput,
    pub asker: GitHubAccount,
}

#[derive(Clone, Debug)]
pub struct OpenNativeAskCommand {
    pub id: String,
    pub repo_id: String,
    pub asker_user_id: String,
    pub title: String,
    pub text_markdown: String,
    pub view: Option<ViewId>,
    pub event_id: String,
    pub now_unix: u64,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "open_request_from_ask"))]
    pub async fn open_request_from_ask(
        &self,
        command: OpenRequestFromAskCommand,
    ) -> Result<StartRequestMutation, PostgresError> {
        let OpenRequestFromAskCommand { mut input, asker } = command;
        let RequestAskOrigin::GitHubIssue {
            github_account_id,
            github_issue_number,
            ..
        } = input.ask.origin
        else {
            return Err(PostgresError::internal_message(
                "only a GitHub issue ask is opened with a GitHub asker",
            ));
        };
        if asker.id != github_account_id {
            return Err(PostgresError::internal_message(
                "an ask must be opened with its asker's GitHub account",
            ));
        }
        let tx = self.db.begin().await?;
        lock_repository(&tx, &input.repo_id, RepositoryLock::Work).await?;
        acquire_aggregate_lock(&tx, "request-start", &input.repo_id).await?;
        acquire_aggregate_lock(&tx, "request", &input.id).await?;
        let repo = repository_access(&tx, &input.repo_id, None)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let facts = OpenRequestFromAskFacts {
            request_id_exists: request_by_id(&tx, &input.id).await?.is_some(),
            github_issue_has_request: request_by_github_issue_number(
                &tx,
                &input.repo_id,
                github_issue_number,
            )
            .await?
            .is_some(),
        };
        input.ask.number = next_ask_number(&tx, &input.repo_id).await?;
        let now_unix = input.now_unix;
        let mutation = open_request_from_ask(facts, input, &repo.views)?;
        save_github_accounts(&tx, &[asker], now_unix).await?;
        insert_request_row(&tx, &mutation.request, &repo.views).await?;
        insert_request_event_row(&tx, &mutation.event).await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "open_native_ask_request"))]
    pub async fn open_native_ask_request(
        &self,
        command: OpenNativeAskCommand,
    ) -> Result<StartRequestMutation, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, &command.repo_id, RepositoryLock::Work).await?;
        super::native_vcs::reject_native_backend(
            &tx,
            &command.repo_id,
            super::native_vcs::NATIVE_REQUESTS_UNAVAILABLE,
        )
        .await?;
        acquire_aggregate_lock(&tx, "request-start", &command.repo_id).await?;
        acquire_aggregate_lock(&tx, "request", &command.id).await?;
        let repo = repository_access(&tx, &command.repo_id, Some(&command.asker_user_id))
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let asker_role = request_actor_role(repo.access.clone());
        let asker_view = repo.access.required_reader_view()?.clone();
        let view = command.view.unwrap_or_else(|| asker_view.clone());
        let facts = OpenNativeAskFacts {
            request_id_exists: request_by_id(&tx, &command.id).await?.is_some(),
            asker_open_ask_count: open_asks_by_asker(&tx, &command.repo_id, &command.asker_user_id)
                .await?,
        };
        let number = next_ask_number(&tx, &command.repo_id).await?;
        let mutation = open_native_ask_request(
            facts,
            OpenNativeAskInput {
                id: command.id,
                repo_id: command.repo_id,
                number,
                asker_user_id: command.asker_user_id,
                asker_role,
                asker_view,
                title: command.title,
                text_markdown: command.text_markdown,
                view,
                event_id: command.event_id,
                now_unix: command.now_unix,
            },
            &repo.views,
        )?;
        insert_request_row(&tx, &mutation.request, &repo.views).await?;
        insert_request_event_row(&tx, &mutation.event).await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_by_github_issue_number"))]
    pub async fn request_by_github_issue_number(
        &self,
        repo_id: &str,
        github_issue_number: u64,
    ) -> Result<Option<Request>, PostgresError> {
        request_by_github_issue_number(self.db.as_ref(), repo_id, github_issue_number).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_by_ask_number"))]
    pub async fn request_by_ask_number(
        &self,
        repo_id: &str,
        ask_number: u64,
    ) -> Result<Option<Request>, PostgresError> {
        request_by_ask_number(self.db.as_ref(), repo_id, ask_number).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_asker"))]
    pub async fn request_asker(
        &self,
        request: &Request,
    ) -> Result<Option<GitHubAccount>, PostgresError> {
        asker(self.db.as_ref(), request).await
    }

    pub async fn begin_request_change_attach(
        &self,
        request_id: &str,
        actor_user_id: &str,
    ) -> Result<RequestTransaction, PostgresError> {
        let tx = self.db.begin().await?;
        let observed = request_by_id(&tx, request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        lock_repository(&tx, &observed.repo_id, RepositoryLock::Work).await?;
        acquire_aggregate_lock(&tx, "request-start", &observed.repo_id).await?;
        RequestTransaction::lock(tx, request_id, actor_user_id).await
    }
}

pub(super) async fn next_ask_number<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<u64, PostgresError> {
    let highest = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT GREATEST(
                COALESCE(MAX(ask_number), 0),
                COALESCE(
                    MAX(
                        CASE
                            WHEN name ~ '^r-[1-9][0-9]{0,18}$'
                             AND substring(name from 3)::numeric <= 9223372036854775807
                            THEN substring(name from 3)::bigint
                            ELSE 0
                        END
                    ),
                    0
                )
            ) AS highest
            FROM scope_requests
            WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await?
        .map(|row| row.try_get::<i64>("", "highest"))
        .transpose()?
        .map(|highest| i64_to_u64(highest, "request ask number"))
        .transpose()?
        .unwrap_or(0);
    highest
        .checked_add(1)
        .ok_or_else(|| PostgresError::internal_message("request ask numbers are exhausted"))
}

pub(super) async fn request_by_ask_number<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    ask_number: u64,
) -> Result<Option<Request>, PostgresError> {
    let Ok(ask_number) = i64::try_from(ask_number) else {
        return Ok(None);
    };
    entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id))
        .filter(entities::request::Column::AskNumber.eq(ask_number))
        .one(conn)
        .await?
        .map(entities::request::Model::try_into_domain)
        .transpose()
}

pub(super) async fn open_asks_by_asker<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    asker_user_id: &str,
) -> Result<usize, PostgresError> {
    let count = entities::request::Entity::find()
        .filter(entities::request::Column::RepoId.eq(repo_id))
        .filter(entities::request::Column::AskerUserId.eq(asker_user_id))
        .filter(entities::request::Column::SubmittedAtUnix.is_null())
        .filter(entities::request::Column::ClosedAtUnix.is_null())
        .filter(entities::request::Column::MergedAtUnix.is_null())
        .count(conn)
        .await?;
    usize::try_from(count).map_err(PostgresError::internal)
}

pub(super) async fn asker<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
) -> Result<Option<GitHubAccount>, PostgresError> {
    let Some(RequestAskOrigin::GitHubIssue {
        github_account_id, ..
    }) = request.ask.as_ref().map(|ask| &ask.origin)
    else {
        return Ok(None);
    };
    github_accounts_by_ids(conn, [*github_account_id].into())
        .await?
        .remove(github_account_id)
        .map(Some)
        .ok_or_else(|| PostgresError::internal_message("request asker account is missing"))
}

#[cfg(test)]
mod tests;
