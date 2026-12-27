use super::{
    RequestStore, entities,
    github::connections::{locked_repository_github_connection, repository_github_connection},
    github::pushes::queue_github_push,
    request_access::{ensure_user_exists, lock_request_repository},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::sql::PgConnExt;
use crate::error::PostgresError;
use scope_domain::{
    requests::{
        GitHubBranch, GitHubCheckResults, GitHubCheckTarget, GitHubPushDestination,
        GitHubTestedCommit, Request, RequestCheckEvaluation, RequestCheckPlan, RequestCheckResults,
        RequestCheckReviewer, RequestRevision, StoppedAutoMergeIntent,
        ensure_approving_reviewed_head, stop_request_auto_merge_for_check_evaluation,
    },
    views::ViewId,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait, ExprTrait,
    IntoActiveModel, QueryFilter, TransactionTrait,
    sea_query::{Expr, OnConflict, Query, SimpleExpr},
};

#[derive(Clone, Debug)]
pub struct RecordRequestChecksCommand {
    pub repository_incarnation: scope_domain::repository::RepositoryIncarnation,
    pub expected_canonical_main_oid: Option<String>,
    pub evaluation: RequestCheckEvaluation,
    pub push_to_github: bool,
}

#[derive(Clone, Debug)]
pub struct ApproveRequestChecksCommand {
    pub repository_incarnation: scope_domain::repository::RepositoryIncarnation,
    pub request_id: String,
    pub actor_user_id: String,
    pub reviewed_head_oid: String,
    pub expected_canonical_main_oid: Option<String>,
    pub tested: Option<GitHubTestedCommit>,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RequestChecksMutation {
    pub evaluation: RequestCheckEvaluation,
    pub queued_github_push: bool,
    pub stopped_auto_merge: Option<StoppedAutoMergeIntent>,
    pub approval_wait_secs: Option<u64>,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "record_request_checks"))]
    pub async fn record_request_checks(
        &self,
        command: RecordRequestChecksCommand,
    ) -> Result<RequestChecksMutation, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(
            &tx,
            command.repository_incarnation.repository_id(),
            RepositoryLock::Work,
        )
        .await?;
        super::acquire_aggregate_lock(&tx, "request", &command.evaluation.request_id).await?;
        let active_auto_merge = super::request_auto_merge::lock_active_intent_for_request(
            &tx,
            &command.evaluation.request_id,
        )
        .await?;
        let request = super::request_rows::request_by_id(&tx, &command.evaluation.request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        let repo = super::repository_access::load_repo_record(&tx, &request.repo_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        if repo.incarnation() != command.repository_incarnation
            || !command.evaluation.matches_request(&request)
        {
            return Err(PostgresError::conflict(
                "request changed while evaluating CI",
            ));
        }
        let revision = super::request_revision_rows::latest_revision_for_request(&tx, &request.id)
            .await?
            .ok_or_else(|| PostgresError::conflict("request has no saved revision"))?;
        if revision.id != command.evaluation.revision_id {
            return Err(PostgresError::conflict(
                "request changed while evaluating CI",
            ));
        }
        let github_repository_id = repository_github_connection(&tx, &request.repo_id)
            .await?
            .map(|connection| connection.github_repository_id);
        if github_repository_id != command.evaluation.github_repository_id {
            return Err(PostgresError::conflict(
                "request check provider changed while evaluating CI",
            ));
        }
        let canonical_main_oid =
            super::request_check_commits::canonical_main_oid(&tx, &request.repo_id).await?;
        if canonical_main_oid != command.expected_canonical_main_oid
            || command
                .evaluation
                .check_commit_base
                .as_ref()
                .is_some_and(|base| canonical_main_oid.as_deref() != Some(&base.canonical_main_oid))
        {
            return Err(PostgresError::conflict("main changed while evaluating CI"));
        }
        if request.is_terminal() {
            return Err(PostgresError::conflict(
                "request can no longer merge, so its CI is not evaluated",
            ));
        }
        if let Some(evaluation) = evaluation_for_head(
            &tx,
            &command.evaluation.request_id,
            &command.evaluation.head_oid,
        )
        .await?
        {
            return Ok(RequestChecksMutation {
                evaluation,
                queued_github_push: false,
                stopped_auto_merge: None,
                approval_wait_secs: None,
            });
        }
        save_evaluation(&tx, &command.evaluation).await?;
        select_current_evaluation(&tx, &command.evaluation).await?;
        let queued_github_push = command.push_to_github
            && queue_tested_commit_push(
                &tx,
                &request,
                &command.evaluation.tested_oid,
                command.evaluation.updated_at_unix,
            )
            .await?;
        let stopped_auto_merge =
            stop_auto_merge_for_evaluation(&tx, active_auto_merge, &request, &command.evaluation)
                .await?;
        tx.commit().await?;
        Ok(RequestChecksMutation {
            evaluation: command.evaluation,
            queued_github_push,
            stopped_auto_merge,
            approval_wait_secs: None,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "approve_request_checks"))]
    pub async fn approve_request_checks(
        &self,
        command: ApproveRequestChecksCommand,
    ) -> Result<RequestChecksMutation, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        let active_auto_merge =
            super::request_auto_merge::lock_active_intent_for_request(&tx, &request.id).await?;
        if repo.record.incarnation() != command.repository_incarnation {
            return Err(PostgresError::conflict(
                "repository changed while approving CI",
            ));
        }
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let approver =
            RequestCheckReviewer::for_actor(&repo.access, &repo.views).ok_or_else(|| {
                PostgresError::permission_denied(RequestCheckReviewer::refusal(
                    &repo.access,
                    &repo.views,
                ))
            })?;
        ensure_approving_reviewed_head(&request, &command.reviewed_head_oid)?;
        let evaluation = evaluation_for_head(&tx, &request.id, &request.change()?.head_oid)
            .await?
            .ok_or_else(|| PostgresError::not_found("request head has no recorded CI"))?;
        if evaluation.asks_github() {
            let github_repository_id = locked_repository_github_connection(&tx, &request.repo_id)
                .await?
                .filter(scope_domain::github::connection::GitHubConnection::is_connected)
                .map(|connection| connection.github_repository_id);
            if github_repository_id != evaluation.github_repository_id {
                return Err(PostgresError::conflict(
                    "request check provider changed while approving CI",
                ));
            }
        }
        if GitHubCheckTarget::for_request(&request, &repo.views) == GitHubCheckTarget::CheckCommit {
            let canonical_main =
                super::request_check_commits::canonical_main_oid(&tx, &request.repo_id).await?;
            if canonical_main != command.expected_canonical_main_oid
                || matches!(
                    &command.tested,
                    Some(GitHubTestedCommit::CheckCommit { base, .. })
                        if canonical_main.as_deref() != Some(&base.canonical_main_oid)
                )
            {
                return Err(PostgresError::conflict("main changed while approving CI"));
            }
        }
        let approval_wait_secs = Some(command.now_unix.saturating_sub(evaluation.created_at_unix));
        let RequestCheckPlan {
            evaluation,
            push_to_github,
        } = RequestCheckPlan::approve(
            &request,
            &repo.views,
            evaluation,
            approver,
            command.tested,
            command.now_unix,
        )?;
        save_evaluation(&tx, &evaluation).await?;
        select_current_evaluation(&tx, &evaluation).await?;
        let queued_github_push = push_to_github
            && queue_tested_commit_push(&tx, &request, &evaluation.tested_oid, command.now_unix)
                .await?;
        let stopped_auto_merge =
            stop_auto_merge_for_evaluation(&tx, active_auto_merge, &request, &evaluation).await?;
        tx.commit().await?;
        Ok(RequestChecksMutation {
            evaluation,
            queued_github_push,
            stopped_auto_merge,
            approval_wait_secs,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "latest_request_revision"))]
    pub async fn latest_request_revision(
        &self,
        request_id: &str,
    ) -> Result<Option<RequestRevision>, PostgresError> {
        super::request_revision_rows::latest_revision_for_request(self.db.as_ref(), request_id)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "latest_request_revision_through"))]
    pub async fn latest_request_revision_through(
        &self,
        request_id: &str,
        through_position: u64,
    ) -> Result<Option<RequestRevision>, PostgresError> {
        super::request_revision_rows::latest_revision_through(
            self.db.as_ref(),
            request_id,
            through_position,
        )
        .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_revision_with_head"))]
    pub async fn request_revision_with_head(
        &self,
        request_id: &str,
        head_oid: &str,
    ) -> Result<Option<RequestRevision>, PostgresError> {
        super::request_revision_rows::latest_revision_with_head(
            self.db.as_ref(),
            request_id,
            head_oid,
        )
        .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_check_evaluation"))]
    pub async fn request_check_evaluation(
        &self,
        request_id: &str,
        head_oid: &str,
    ) -> Result<Option<RequestCheckEvaluation>, PostgresError> {
        evaluation_for_head(self.db.as_ref(), request_id, head_oid).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_check_evaluation_testing"))]
    pub async fn request_check_evaluation_testing(
        &self,
        request_id: &str,
        tested_oid: &str,
    ) -> Result<Option<RequestCheckEvaluation>, PostgresError> {
        evaluation_testing(self.db.as_ref(), request_id, tested_oid).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_check_results"))]
    pub async fn request_check_results(
        &self,
        repo_id: &str,
        evaluations: &[RequestCheckEvaluation],
    ) -> Result<RequestCheckResults, PostgresError> {
        request_check_results(self.db.as_ref(), repo_id, evaluations).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_check_evaluations"))]
    pub async fn request_check_evaluations(
        &self,
        heads: &[(String, String)],
    ) -> Result<Vec<RequestCheckEvaluation>, PostgresError> {
        evaluations_for_heads(self.db.as_ref(), heads).await
    }
}

async fn evaluation_testing<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    tested_oid: &str,
) -> Result<Option<RequestCheckEvaluation>, PostgresError> {
    use entities::request_check_evaluation::{Column, Entity, Model};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::TestedOid.eq(tested_oid))
        .filter(is_current_evaluation())
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

async fn evaluations_for_heads<C: ConnectionTrait>(
    conn: &C,
    heads: &[(String, String)],
) -> Result<Vec<RequestCheckEvaluation>, PostgresError> {
    use entities::request_check_evaluation::{Entity, Model};
    if heads.is_empty() {
        return Ok(Vec::new());
    }
    Entity::find()
        .filter(head_pairs_condition(heads))
        .filter(is_current_evaluation())
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect()
}

fn is_current_evaluation() -> SimpleExpr {
    use entities::request::{Column, Entity};
    use entities::request_check_evaluation as evaluation;
    Expr::exists(
        Query::select()
            .expr(Expr::val(1))
            .from(Entity)
            .and_where(
                Expr::col((Entity, Column::Id))
                    .equals((evaluation::Entity, evaluation::Column::RequestId)),
            )
            .and_where(
                Expr::col((Entity, Column::CurrentCheckEvaluationId))
                    .equals((evaluation::Entity, evaluation::Column::Id)),
            )
            .to_owned(),
    )
}

fn head_pairs_condition(heads: &[(String, String)]) -> Condition {
    heads
        .iter()
        .fold(Condition::any(), |condition, (request_id, head_oid)| {
            condition.add(
                Condition::all()
                    .add(
                        entities::request_check_evaluation::Column::RequestId
                            .eq(request_id.clone()),
                    )
                    .add(entities::request_check_evaluation::Column::HeadOid.eq(head_oid.clone())),
            )
        })
}

pub(in crate::db) async fn request_check_results<'a, C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    evaluations: impl IntoIterator<Item = &'a RequestCheckEvaluation>,
) -> Result<RequestCheckResults, PostgresError> {
    let mut tested_oids = Vec::new();
    let mut github_request_ids = Vec::new();
    let mut check_commit_request_ids = Vec::new();
    let mut github_destinations = Vec::new();
    for evaluation in evaluations {
        if evaluation.asks_github() {
            github_destinations.push(evaluation.github_repository_id);
            tested_oids.push(evaluation.tested_oid.clone());
            if evaluation.tests_check_commit() {
                check_commit_request_ids.push(evaluation.request_id.clone());
            } else {
                github_request_ids.push(evaluation.request_id.clone());
            }
        }
    }
    let connection = if tested_oids.is_empty() {
        None
    } else {
        repository_github_connection(conn, repo_id)
            .await?
            .filter(|connection| {
                connection.is_connected()
                    && github_destinations
                        .iter()
                        .all(|destination| *destination == Some(connection.github_repository_id))
            })
    };
    let withheld_from_github = match &connection {
        Some(connection) if !connection.may_receive_private_requests() => {
            let views = super::repository_access::repository_views(conn, repo_id).await?;
            let mut withheld =
                requests_outside_anyone_view(conn, &github_request_ids, views.anyone()).await?;
            withheld.extend(check_commit_request_ids.iter().cloned());
            withheld
        }
        _ => Vec::new(),
    };
    let github = if tested_oids.is_empty() {
        GitHubCheckResults::Connected(Vec::new())
    } else if let Some(connection) = connection {
        GitHubCheckResults::Connected(
            super::github::check_runs::latest_github_check_runs(
                conn,
                repo_id,
                connection.github_repository_id,
                &tested_oids,
            )
            .await?,
        )
    } else {
        GitHubCheckResults::Disconnected
    };
    let canonical_main_oid = if check_commit_request_ids.is_empty() {
        None
    } else {
        super::request_check_commits::canonical_main_oid(conn, repo_id).await?
    };
    Ok(RequestCheckResults {
        github,
        withheld_from_github,
        canonical_main_oid,
    })
}

async fn requests_outside_anyone_view<C: ConnectionTrait>(
    conn: &C,
    request_ids: &[String],
    anyone: Option<&ViewId>,
) -> Result<Vec<String>, PostgresError> {
    use entities::request::{Column, Entity};
    let mut query = Entity::find().filter(Column::Id.is_in(request_ids.iter().cloned()));
    if let Some(anyone) = anyone {
        query = query.filter(Column::Audience.ne(anyone.as_str().to_string()));
    }
    Ok(query
        .all(conn)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect())
}

pub(super) async fn stop_auto_merge_for_evaluation(
    tx: &DatabaseTransaction,
    active_auto_merge: Option<super::request_auto_merge::StoredIntent>,
    request: &Request,
    evaluation: &RequestCheckEvaluation,
) -> Result<Option<StoppedAutoMergeIntent>, PostgresError> {
    if let Some(stored) = active_auto_merge
        && let Some(stopped) = stop_request_auto_merge_for_check_evaluation(
            request,
            &stored.intent,
            evaluation,
            super::request_auto_merge::automatic_event_id("stopped", &stored.intent.id),
        )?
    {
        super::request_auto_merge::persist_existing_auto_merge_mutation(tx, stored.model, &stopped)
            .await?;
        return Ok(stopped.stopped());
    }
    Ok(None)
}

pub(super) async fn queue_tested_commit_push(
    tx: &DatabaseTransaction,
    request: &Request,
    tested_oid: &str,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let Some(connection) = repository_github_connection(tx, &request.repo_id).await? else {
        return Ok(false);
    };
    let queued = queue_github_push(
        tx,
        &request.repo_id,
        &GitHubBranch::Request(request.id.clone()),
        Some(tested_oid),
        &GitHubPushDestination::of(&connection),
        now_unix,
    )
    .await?;
    Ok(queued.is_some())
}

pub(super) async fn evaluation_for_head<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    head_oid: &str,
) -> Result<Option<RequestCheckEvaluation>, PostgresError> {
    use entities::request_check_evaluation::{Column, Entity, Model};
    let current_evaluation = Query::select()
        .column(entities::request::Column::CurrentCheckEvaluationId)
        .from(entities::request::Entity)
        .and_where(entities::request::Column::Id.eq(request_id))
        .and_where(entities::request::Column::HeadOid.eq(head_oid))
        .to_owned();
    Entity::find()
        .filter(Column::Id.in_subquery(current_evaluation))
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::HeadOid.eq(head_oid))
        .one(conn)
        .await?
        .map(Model::try_into_domain)
        .transpose()
}

pub(super) async fn save_evaluation(
    tx: &DatabaseTransaction,
    evaluation: &RequestCheckEvaluation,
) -> Result<(), PostgresError> {
    use entities::request_check_evaluation::{Column, Entity, Model};
    evaluation.ensure_identity()?;
    let model = Model::from_domain(evaluation)?;
    Entity::insert(model.into_active_model())
        .on_conflict(
            OnConflict::column(Column::Id)
                .update_columns([
                    Column::BaseVersion,
                    Column::ChangesGithubWorkflows,
                    Column::ChangesBuildScripts,
                    Column::State,
                    Column::Message,
                    Column::Checks,
                    Column::UpdatedAtUnix,
                ])
                .to_owned(),
        )
        .exec(tx)
        .await?;
    Ok(())
}

pub(super) async fn select_current_evaluation(
    tx: &DatabaseTransaction,
    evaluation: &RequestCheckEvaluation,
) -> Result<(), PostgresError> {
    tx.pg_run(
        "UPDATE scope_requests SET current_check_evaluation_id = $2 WHERE id = $1",
        [
            evaluation.request_id.clone().into(),
            evaluation.id.clone().into(),
        ],
    )
    .await
}

pub(super) async fn clear_current_evaluation(
    tx: &DatabaseTransaction,
    request_id: &str,
) -> Result<(), PostgresError> {
    tx.pg_run(
        "UPDATE scope_requests SET current_check_evaluation_id = NULL WHERE id = $1",
        [request_id.into()],
    )
    .await
}

#[cfg(test)]
mod tests;
