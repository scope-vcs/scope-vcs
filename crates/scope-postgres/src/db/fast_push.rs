use super::{
    RepositoryMutationResult, RepositoryStore,
    content_push_transactions::accept_and_persist_content_push,
    entities,
    git_compaction::commit_scheduling_git_compaction,
    request_merge::{LandedRequestCandidate, LandedRequestCompletion, complete_main_push},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use {
    crate::error::PostgresError,
    scope_domain::{
        landing_file::RepositoryLandingFileMutation,
        repo_config::RepoConfig,
        repository::access::repository_push_policy_for_user_id,
        repository::{RepoLifecycleState, RepositoryIncarnation},
        reviewed_updates::content::{
            ReviewedUpdateAuthorization, ReviewedUpdateInput, authorize_reviewed_update,
        },
    },
};

pub struct ApplyContentOnlyPushCommand {
    pub incarnation: RepositoryIncarnation,
    pub owner: String,
    pub name: String,
    pub author_id: String,
    pub expected_git_frontier: scope_domain::repository::git::GitFrontier,
    pub update: ReviewedUpdateInput,
    pub landing_file_mutation: RepositoryLandingFileMutation,
    pub landed_request_candidates: Vec<LandedRequestCandidate>,
    pub now_unix: u64,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "apply_content_only_push"))]
    pub async fn apply_content_only_push(
        &self,
        command: ApplyContentOnlyPushCommand,
    ) -> Result<
        Option<RepositoryMutationResult<scope_domain::repository::git::GitHead>>,
        PostgresError,
    > {
        let ApplyContentOnlyPushCommand {
            incarnation,
            owner,
            name,
            author_id,
            expected_git_frontier,
            update,
            landing_file_mutation,
            landed_request_candidates,
            now_unix,
        } = command;
        let repo_id = scope_domain::repository::repo_id(&owner, &name);
        let tx = self.db.begin().await?;
        lock_repository(&tx, &repo_id, RepositoryLock::MainWrite).await?;
        super::native_vcs::reject_native_backend(
            &tx,
            &repo_id,
            "repository moved to native Scope VCS; push changes with scope workspace push",
        )
        .await?;
        let repo_row = entities::repository::Entity::find_by_id(repo_id.clone())
            .one(&tx)
            .await?
            .ok_or_else(|| PostgresError::not_found(format!("repo {owner}/{name} not found")))?;
        if repo_row.incarnation_id != incarnation.incarnation_id()
            || repo_row.id != incarnation.repository_id()
        {
            return Err(PostgresError::conflict(
                "repository was recreated since push preparation",
            ));
        }
        let publication_state: RepoLifecycleState =
            entities::decode_enum(repo_row.publication_state.clone())?;
        if publication_state != RepoLifecycleState::Ready {
            return Ok(None);
        }
        let head = entities::git_head::Entity::find_by_id(repo_id.clone())
            .one(&tx)
            .await?
            .ok_or_else(|| PostgresError::conflict("repo has no accepted Git head"))?
            .try_into_domain()?;
        if head.frontier() != expected_git_frontier {
            return Err(PostgresError::repository_moved(
                "repo changed since push was reviewed; rerun scope push --main",
            ));
        }
        let member_permissions = entities::repository_member::Entity::find()
            .filter(entities::repository_member::Column::RepoId.eq(repo_id.clone()))
            .filter(entities::repository_member::Column::UserId.eq(author_id.clone()))
            .one(&tx)
            .await?
            .map(entities::repository_member::Model::try_into_domain)
            .transpose()?
            .map(|member| member.permissions);
        let current_config: RepoConfig = serde_json::from_value(repo_row.repo_config.clone())
            .map_err(PostgresError::internal)?;
        let push_policy = repository_push_policy_for_user_id(
            &repo_row.owner_user_id,
            publication_state,
            member_permissions,
            &author_id,
            current_config.views(),
        );
        let main_gate = scope_domain::requests::evaluate_merge_gate(
            scope_domain::requests::MergeGateInput::AuthorizedMainPush {
                repository_lifecycle: publication_state,
                access: &push_policy.access,
                views: current_config.views(),
            },
        );
        if main_gate.authority()
            != Some(scope_domain::requests::MergeGateAuthority::AuthorizedMainPush)
        {
            return Err(PostgresError::permission_denied(
                main_gate.refusal().unwrap_or("main push access required"),
            ));
        }
        authorize_reviewed_update(ReviewedUpdateAuthorization {
            access: push_policy.access,
            push_mode: push_policy.mode,
            current_config: &current_config,
            proposed_config: &update.config,
        })?;
        let Some(persisted) =
            accept_and_persist_content_push(&tx, repo_row, update, landing_file_mutation, now_unix)
                .await?
        else {
            return Ok(None);
        };
        let mut stopped_auto_merges = Vec::new();
        let completed_landed_requests = complete_main_push(
            &tx,
            &repo_id,
            &persisted.git_head.head_oid,
            LandedRequestCompletion {
                actor_user_id: author_id,
                candidates: landed_request_candidates,
            },
            now_unix,
            &mut stopped_auto_merges,
        )
        .await?;
        commit_scheduling_git_compaction(tx, &repo_id, now_unix).await?;
        Ok(Some(RepositoryMutationResult {
            result: persisted.git_head,
            completed_landed_requests,
            queued_main_publication: persisted.queued_main_publication,
            stopped_auto_merges,
        }))
    }
}
