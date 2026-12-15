use super::request_checks::RequestChecksMutation;
use super::{
    RequestStore, entities,
    request_checks::{
        evaluation_for_head, queue_tested_commit_push, save_evaluation, select_current_evaluation,
        stop_auto_merge_for_evaluation,
    },
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::repository::RepositoryIncarnation;
use scope_domain::requests::{GitHubTestedCommit, Request, RequestCheckPlan};
use sea_orm::{ConnectionTrait, TransactionTrait};

#[derive(Clone, Debug)]
pub struct RebuildCheckCommitCommand {
    pub repository_incarnation: scope_domain::repository::RepositoryIncarnation,
    pub request_id: String,
    pub head_oid: String,
    pub expected_evaluation_id: String,
    pub replaced_tested_oid: String,
    pub expected_canonical_main_oid: Option<String>,
    pub tested: GitHubTestedCommit,
    pub now_unix: u64,
}

impl RequestStore {
    pub async fn request_check_base(&self, repo_id: &str) -> Result<Option<String>, PostgresError> {
        canonical_main_oid(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "rebuild_request_check_commit"))]
    pub async fn rebuild_request_check_commit(
        &self,
        command: RebuildCheckCommitCommand,
    ) -> Result<Option<RequestChecksMutation>, PostgresError> {
        self.replace_tested_commit(command, false).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "retarget_request_tested_commit"))]
    pub async fn retarget_request_tested_commit(
        &self,
        command: RebuildCheckCommitCommand,
    ) -> Result<Option<RequestChecksMutation>, PostgresError> {
        self.replace_tested_commit(command, true).await
    }

    async fn replace_tested_commit(
        &self,
        command: RebuildCheckCommitCommand,
        retarget: bool,
    ) -> Result<Option<RequestChecksMutation>, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(
            &tx,
            command.repository_incarnation.repository_id(),
            RepositoryLock::Work,
        )
        .await?;
        super::acquire_aggregate_lock(&tx, "request", &command.request_id).await?;
        let active_auto_merge =
            super::request_auto_merge::lock_active_intent_for_request(&tx, &command.request_id)
                .await?;
        let request = super::request_rows::request_by_id(&tx, &command.request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        let Some(evaluation) = evaluation_for_head(&tx, &request.id, &command.head_oid).await?
        else {
            return Ok(None);
        };
        let canonical_main = canonical_main_oid(&tx, &request.repo_id).await?;
        let repo = super::repository_access::load_repo_record(&tx, &request.repo_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        if repo.incarnation() != command.repository_incarnation
            || canonical_main != command.expected_canonical_main_oid
        {
            return Ok(None);
        }
        if let GitHubTestedCommit::CheckCommit { base, .. } = &command.tested
            && canonical_main.as_deref() != Some(&base.canonical_main_oid)
        {
            return Ok(None);
        }

        if request.is_terminal()
            || request.change()?.head_oid != command.head_oid
            || evaluation.id != command.expected_evaluation_id
            || evaluation.tested_oid != command.replaced_tested_oid
            || !(retarget || evaluation.needs_new_check_commit(canonical_main.as_deref()))
        {
            return Ok(None);
        }
        let RequestCheckPlan {
            evaluation,
            push_to_github,
        } = RequestCheckPlan::rebuild_check_commit(
            &request,
            evaluation,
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
        Ok(Some(RequestChecksMutation {
            evaluation,
            queued_github_push,
            stopped_auto_merge,
            approval_wait_secs: None,
        }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "forget_request_check_evaluation"))]
    pub async fn forget_request_check_evaluation(
        &self,
        request_id: &str,
        evaluation_id: &str,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "UPDATE scope_requests SET current_check_evaluation_id = NULL
                  WHERE id = $1 AND current_check_evaluation_id = $2",
                [request_id.into(), evaluation_id.into()],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "requests_needing_new_check_commit"))]
    pub async fn requests_needing_new_check_commit(
        &self,
        repo_id: &str,
    ) -> Result<Vec<Request>, PostgresError> {
        self.db
            .as_ref()
            .pg_model_all::<entities::request::Model>(
                r#"
                SELECT request.*
                  FROM scope_request_check_evaluations evaluation
                  JOIN scope_requests request
                    ON request.id = evaluation.request_id
                   AND request.current_check_evaluation_id = evaluation.id
                 WHERE request.repo_id = $1
                   AND request.merged_at_unix IS NULL
                   AND request.closed_at_unix IS NULL
                   AND evaluation.state = 'started'
                   AND evaluation.check_private_main_oid IS NOT NULL
                   AND evaluation.check_private_main_oid IS DISTINCT FROM $2
                 ORDER BY request.id
                "#,
                [
                    repo_id.into(),
                    canonical_main_oid(self.db.as_ref(), repo_id).await?.into(),
                ],
            )
            .await?
            .into_iter()
            .map(entities::request::Model::try_into_domain)
            .collect()
    }
}

pub(super) async fn canonical_main_oid<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Option<String>, PostgresError> {
    super::native_vcs::main_oid(conn, repo_id, None).await
}

impl RequestStore {
    pub async fn requests_needing_check_recovery(
        &self,
        after_id: Option<&str>,
        limit: u64,
    ) -> Result<Vec<Request>, PostgresError> {
        self.db.as_ref().pg_model_all::<entities::request::Model>(r#"SELECT request.* FROM scope_requests request
             LEFT JOIN scope_request_check_evaluations evaluation ON evaluation.id = request.current_check_evaluation_id
             LEFT JOIN LATERAL (
               SELECT state.main_oid FROM scope_vcs_main_states state
               WHERE state.repo_id = request.repo_id ORDER BY state.repo_seq DESC LIMIT 1
             ) native_head ON TRUE
             WHERE request.merged_at_unix IS NULL AND request.closed_at_unix IS NULL
               AND ($1::text IS NULL OR request.id > $1)
               AND EXISTS (SELECT 1 FROM scope_request_revisions revision WHERE revision.request_id = request.id AND revision.new_head_oid = request.head_oid)
               AND (evaluation.request_id IS NULL
                    OR (evaluation.state = 'started' AND evaluation.check_private_main_oid IS NOT NULL
                        AND evaluation.check_private_main_oid IS DISTINCT FROM native_head.main_oid)
                    OR ((evaluation.changes_github_workflows IS NULL OR evaluation.changes_build_scripts IS NULL)
                        AND jsonb_array_length(evaluation.checks) > 0))
             ORDER BY request.id LIMIT $2"#, [after_id.map(str::to_string).into(), limit.to_i64("request check recovery page size")?.into()]).await?
          .into_iter().map(entities::request::Model::try_into_domain).collect()
    }

    pub async fn record_request_check_risk_changes(
        &self,
        incarnation: &RepositoryIncarnation,
        request: &Request,
        workflows_changed: bool,
        build_scripts_changed: bool,
    ) -> Result<bool, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, incarnation.repository_id(), RepositoryLock::Work).await?;
        super::acquire_aggregate_lock(&tx, "request", &request.id).await?;
        let repo = super::repository_access::load_repo_record(&tx, &request.repo_id).await?;
        let current = super::request_rows::request_by_id(&tx, &request.id).await?;
        if !repo.is_some_and(|repo| repo.incarnation() == *incarnation)
            || !current.is_some_and(|current| {
                current
                    .change
                    .as_ref()
                    .zip(request.change.as_ref())
                    .is_some_and(|(current, request)| {
                        current.head_oid == request.head_oid
                            && current.base == request.base
                            && current.base_version == request.base_version
                    })
                    && !current.is_terminal()
            })
        {
            return Ok(false);
        }
        let Some(mut evaluation) = super::request_checks::evaluation_for_head(
            &tx,
            &request.id,
            &request.change()?.head_oid,
        )
        .await?
        .filter(|evaluation| {
            evaluation.changes_github_workflows.is_none()
                || evaluation.changes_build_scripts.is_none()
        }) else {
            return Ok(false);
        };
        if evaluation.changes_github_workflows.is_none() {
            evaluation.changes_github_workflows = Some(workflows_changed);
        }
        if evaluation.changes_build_scripts.is_none() {
            evaluation.changes_build_scripts = Some(build_scripts_changed);
        }
        super::request_checks::save_evaluation(&tx, &evaluation).await?;
        tx.commit().await?;
        Ok(true)
    }
}
