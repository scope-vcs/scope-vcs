use super::{
    RequestStore, entities,
    request_access::{ensure_user_exists, lock_request_repository, request_policy_for_user},
    request_invitees::request_is_invitee,
};
use crate::error::PostgresError;
use scope_domain::requests::{
    ApplyRequestAttentionInput, Request, RequestAttention, RequestAttentionAction, RequestClaim,
    RequestQueueClassification, RequestQueueFacts, apply_request_attention_action,
    classify_request_queue_item, reactivate_author_attention_for_github_review,
    reactivate_request_attention,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter, QuerySelect,
    QueryTrait, TransactionTrait, sea_query::OnConflict,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ApplyRequestAttentionCommand {
    pub repo_id: String,
    pub request_id: String,
    pub actor_user_id: String,
    pub expected_activity_version: u64,
    pub action: RequestAttentionAction,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RequestAttentionResult {
    pub attention: RequestQueueClassification,
    pub claim: Option<RequestClaim>,
    pub activity_version: u64,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "apply_request_attention"))]
    pub async fn apply_request_attention(
        &self,
        command: ApplyRequestAttentionCommand,
    ) -> Result<RequestAttentionResult, PostgresError> {
        let db = Arc::clone(&self.db);
        let tx = db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        if request.repo_id != command.repo_id
            || !request_policy_for_user(&tx, &repo, &request, &command.actor_user_id)
                .await?
                .exact_visible
        {
            return Err(PostgresError::not_found("request not found"));
        }
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let existing_attention =
            attention_for_user(&tx, &request.id, &command.actor_user_id).await?;
        let existing_claim = claim_for_request(&tx, &request.id).await?;
        let mutation = apply_request_attention_action(ApplyRequestAttentionInput {
            request: &request,
            actor_user_id: &command.actor_user_id,
            actor_is_maintainer: repo.access.is_maintainer(),
            expected_activity_version: command.expected_activity_version,
            existing_attention: existing_attention.as_ref(),
            existing_claim: existing_claim.as_ref(),
            action: command.action,
            now_unix: command.now_unix,
        })?;
        match &mutation.attention {
            Some(attention) => save_attention(&tx, attention).await?,
            None => delete_attention(&tx, &request.id, &command.actor_user_id).await?,
        }
        if mutation.claim != existing_claim {
            match &mutation.claim {
                Some(claim) => save_claim(&tx, claim).await?,
                None => delete_claim(&tx, &request.id).await?,
            }
        }
        let is_invitee = request_is_invitee(&tx, &request.id, &command.actor_user_id).await?;
        let classification = classify_request_queue_item(RequestQueueFacts {
            request_state: request.state(),
            request_activity_version: request.activity_version,
            request_author_user_id: request.author_user_id.as_deref(),
            viewer_user_id: Some(&command.actor_user_id),
            viewer_is_maintainer: repo.access.is_maintainer(),
            viewer_is_invitee: is_invitee,
            attention: mutation.attention.as_ref(),
            claim: mutation.claim.as_ref(),
            now_unix: command.now_unix,
        });
        tx.commit().await?;
        Ok(RequestAttentionResult {
            attention: classification,
            claim: mutation.claim,
            activity_version: request.activity_version,
        })
    }
}

pub(super) async fn remove_member_attention<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    user_id: &str,
) -> Result<(), PostgresError> {
    let requests = entities::request::Entity::find()
        .select_only()
        .column(entities::request::Column::Id)
        .filter(entities::request::Column::RepoId.eq(repo_id))
        .into_query();
    entities::request_claim::Entity::delete_many()
        .filter(entities::request_claim::Column::ClaimerUserId.eq(user_id))
        .filter(entities::request_claim::Column::RequestId.in_subquery(requests.clone()))
        .exec(conn)
        .await?;
    entities::request_attention_state::Entity::delete_many()
        .filter(entities::request_attention_state::Column::UserId.eq(user_id))
        .filter(entities::request_attention_state::Column::RequestId.in_subquery(requests))
        .exec(conn)
        .await?;
    Ok(())
}

pub(super) async fn wait_after_own_reply<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
    actor_user_id: &str,
    actor_is_maintainer: bool,
    reply_position: u64,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let existing_attention = attention_for_user(conn, &request.id, actor_user_id).await?;
    let existing_claim = claim_for_request(conn, &request.id).await?;
    let mutation = apply_request_attention_action(ApplyRequestAttentionInput {
        request,
        actor_user_id,
        actor_is_maintainer,
        expected_activity_version: reply_position,
        existing_attention: existing_attention.as_ref(),
        existing_claim: existing_claim.as_ref(),
        action: RequestAttentionAction::Wait,
        now_unix,
    })?;
    match &mutation.attention {
        Some(attention) => save_attention(conn, attention).await,
        None => Err(PostgresError::internal_message(
            "waiting after a reply must record attention",
        )),
    }
}

pub(super) async fn reactivate_attention_for_activity<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    actor_user_id: &str,
    activity_version: u64,
    now_unix: u64,
) -> Result<(), PostgresError> {
    update_attentions(conn, request_id, |state| {
        reactivate_request_attention(state, actor_user_id, activity_version, now_unix)
    })
    .await
}

pub(super) async fn reactivate_author_attention_for_github_activity<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
    now_unix: u64,
) -> Result<(), PostgresError> {
    update_attentions(conn, &request.id, |state| {
        reactivate_author_attention_for_github_review(state, request, now_unix)
    })
    .await
}

pub(super) async fn reactivate_attention_for_stack_blocker<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    activity_version: u64,
    now_unix: u64,
) -> Result<(), PostgresError> {
    update_attentions(conn, request_id, |state| {
        scope_domain::requests::reactivate_request_attention_for_stack_blocker(
            state,
            activity_version,
            now_unix,
        )
    })
    .await
}

async fn update_attentions<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    transition: impl Fn(&RequestAttention) -> Option<RequestAttention>,
) -> Result<(), PostgresError> {
    let states = entities::request_attention_state::Entity::find()
        .filter(entities::request_attention_state::Column::RequestId.eq(request_id))
        .all(conn)
        .await?;
    for state in states {
        let state = state.try_into_domain()?;
        if let Some(active) = transition(&state) {
            save_attention(conn, &active).await?;
        }
    }
    Ok(())
}

async fn attention_for_user<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<Option<RequestAttention>, PostgresError> {
    entities::request_attention_state::Entity::find_by_id((
        request_id.to_string(),
        user_id.to_string(),
    ))
    .one(conn)
    .await?
    .map(entities::request_attention_state::Model::try_into_domain)
    .transpose()
}

async fn claim_for_request<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<RequestClaim>, PostgresError> {
    entities::request_claim::Entity::find_by_id(request_id.to_string())
        .one(conn)
        .await?
        .map(entities::request_claim::Model::try_into_domain)
        .transpose()
}

async fn save_attention<C: ConnectionTrait>(
    conn: &C,
    attention: &RequestAttention,
) -> Result<(), PostgresError> {
    entities::request_attention_state::Entity::insert(
        entities::request_attention_state::Model::from_domain(attention)?.into_active_model(),
    )
    .on_conflict(
        OnConflict::columns([
            entities::request_attention_state::Column::RequestId,
            entities::request_attention_state::Column::UserId,
        ])
        .update_columns([
            entities::request_attention_state::Column::State,
            entities::request_attention_state::Column::Reason,
            entities::request_attention_state::Column::ThroughActivityVersion,
            entities::request_attention_state::Column::SnoozedUntilUnix,
            entities::request_attention_state::Column::UpdatedAtUnix,
            entities::request_attention_state::Column::Revision,
        ])
        .to_owned(),
    )
    .exec(conn)
    .await?;
    Ok(())
}

async fn delete_attention<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<(), PostgresError> {
    entities::request_attention_state::Entity::delete_by_id((
        request_id.to_string(),
        user_id.to_string(),
    ))
    .exec(conn)
    .await?;
    Ok(())
}

async fn delete_claim<C: ConnectionTrait>(conn: &C, request_id: &str) -> Result<(), PostgresError> {
    entities::request_claim::Entity::delete_by_id(request_id.to_string())
        .exec(conn)
        .await?;
    Ok(())
}

async fn save_claim<C: ConnectionTrait>(
    conn: &C,
    claim: &RequestClaim,
) -> Result<(), PostgresError> {
    entities::request_claim::Entity::insert(
        entities::request_claim::Model::from_domain(claim)?.into_active_model(),
    )
    .on_conflict(
        OnConflict::column(entities::request_claim::Column::RequestId)
            .update_columns([
                entities::request_claim::Column::ClaimerUserId,
                entities::request_claim::Column::UpdatedAtUnix,
            ])
            .to_owned(),
    )
    .exec(conn)
    .await?;
    Ok(())
}
