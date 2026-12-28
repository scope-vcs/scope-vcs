use super::{
    GeneratedIdKind, RequestStore, acquire_aggregate_lock, entities,
    generated_ids::generate_id,
    request_access::{ensure_user_exists, lock_request_repository},
    request_checks::{evaluation_for_head, request_check_results},
    request_revision_rows::latest_revision_for_request,
    request_rows::{insert_request_event_row, request_by_id, save_request_row},
};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::requests::{
    AuthorizeRequestAutoMergeInput, CancelRequestAutoMergeInput, MergeGateInput, Request,
    RequestActor, RequestAutoMergeIntent, RequestAutoMergeMutation, RequestAutoMergeStopReason,
    RequestMergeSubject, RequestViewer, StoppedAutoMergeIntent, authorize_request_auto_merge,
    cancel_request_auto_merge, evaluate_merge_gate, request_auto_merge_readiness,
    request_checks_outcome, stop_request_auto_merge,
};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, ExprTrait, IntoActiveModel,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait, TransactionTrait,
    sea_query::{Expr, Func, LockBehavior, LockType},
};

#[derive(Clone, Debug)]
pub struct AuthorizeRequestAutoMergeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub expected_revision_id: String,
    pub expected_head_oid: String,
    pub intent_id: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct CancelRequestAutoMergeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub expected_intent_id: String,
    pub event_id: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct ClaimDueRequestAutoMergesCommand {
    pub now_unix: u64,
    pub lease_expires_at_unix: u64,
    pub limit: u64,
}

#[derive(Clone, Debug)]
pub struct ClaimedRequestAutoMerge {
    pub intent: RequestAutoMergeIntent,
    pub claim_token: String,
    pub claim_expires_at_unix: u64,
    pub attempt: u32,
    pub owner: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct ReleaseRequestAutoMergeClaimCommand {
    pub intent_id: String,
    pub claim_token: String,
    pub next_attempt_at_unix: u64,
    pub last_error: Option<String>,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct StopClaimedRequestAutoMergeCommand {
    pub intent_id: String,
    pub claim_token: String,
    pub reason: RequestAutoMergeStopReason,
    pub event_id: String,
    pub now_unix: u64,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "authorize_request_auto_merge"))]
    pub async fn authorize_request_auto_merge(
        &self,
        command: AuthorizeRequestAutoMergeCommand,
    ) -> Result<RequestAutoMergeMutation, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let revision = latest_revision_for_request(&tx, &request.id)
            .await?
            .ok_or_else(|| PostgresError::conflict("request has no recorded revision"))?;
        let current = lock_active_intent_for_request(&tx, &request.id).await?;
        let viewer = RequestViewer::new(repo.access.clone(), Some(&command.actor_user_id), false);
        let evaluation = evaluation_for_head(&tx, &request.id, &request.change()?.head_oid)
            .await?
            .filter(|evaluation| {
                evaluation.revision_id == revision.id && evaluation.matches_request(&request)
            });
        let results = request_check_results(&tx, &request.repo_id, evaluation.as_ref()).await?;
        let gate = evaluate_merge_gate(MergeGateInput {
            repository_lifecycle: repo.record.lifecycle_state,
            subject: RequestMergeSubject::new(
                &request,
                &super::native_vcs::view_mains(&tx, &request.repo_id, &repo.views).await?,
            ),
            viewer: &viewer,
            views: &repo.views,
            checks: request_checks_outcome(
                &request.id,
                &request.change()?.head_oid,
                evaluation.as_ref(),
                &results,
            ),
            reviews: super::github::review_bot_statuses::reviews_outcome(
                &tx,
                &request,
                &repo.views,
            )
            .await?,
        });
        let mutation = authorize_request_auto_merge(
            &request,
            RequestActor {
                access: &repo.access,
                is_invitee: false,
                views: &repo.views,
            },
            &revision,
            current.as_ref().map(|row| &row.intent),
            AuthorizeRequestAutoMergeInput {
                id: command.intent_id,
                repo_id: request.repo_id.clone(),
                repository_incarnation_id: repo.record.incarnation_id.clone(),
                request_id: command.request_id,
                readiness: request_auto_merge_readiness(gate),
                actor_user_id: command.actor_user_id,
                expected_revision_id: command.expected_revision_id,
                expected_head_oid: command.expected_head_oid,
                event_id: command.event_id,
                now_unix: command.now_unix,
            },
        )?;
        if !super::request_transaction::alternatives::open_others(&tx, &request)
            .await?
            .is_empty()
        {
            return Err(PostgresError::conflict(
                "Choose an approach to merge while multiple approaches are open.",
            ));
        }
        persist_new_auto_merge_mutation(&tx, &mutation).await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "cancel_request_auto_merge"))]
    pub async fn cancel_request_auto_merge(
        &self,
        command: CancelRequestAutoMergeCommand,
    ) -> Result<RequestAutoMergeMutation, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let current = lock_active_intent_for_request(&tx, &request.id)
            .await?
            .ok_or_else(|| PostgresError::conflict("auto-merge is not active"))?;
        let mutation = cancel_request_auto_merge(
            &request,
            &current.intent,
            CancelRequestAutoMergeInput {
                request_id: command.request_id,
                actor_user_id: command.actor_user_id,
                actor_is_maintainer: repo.access.is_maintainer(),
                expected_intent_id: command.expected_intent_id,
                event_id: command.event_id,
                now_unix: command.now_unix,
            },
        )?;
        persist_existing_auto_merge_mutation(&tx, current.model, &mutation).await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_auto_merge_intent"))]
    pub async fn request_auto_merge_intent(
        &self,
        request_id: &str,
    ) -> Result<Option<RequestAutoMergeIntent>, PostgresError> {
        latest_intent(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_request_auto_merges"))]
    pub async fn claim_due_request_auto_merges(
        &self,
        command: ClaimDueRequestAutoMergesCommand,
    ) -> Result<Vec<ClaimedRequestAutoMerge>, PostgresError> {
        use entities::request_auto_merge_intent::{Column, Entity};
        if command.limit == 0 {
            return Ok(Vec::new());
        }
        if command.lease_expires_at_unix <= command.now_unix {
            return Err(PostgresError::invalid_input(
                "auto-merge claim expiry must be in the future",
            ));
        }
        let now = command.now_unix.to_i64("auto-merge claim time")?;
        let lease_expires = command
            .lease_expires_at_unix
            .to_i64("auto-merge claim expiry")?;
        let tx = self.db.begin().await?;
        let query = Entity::find()
            .filter(Column::Status.eq(entities::request_auto_merge_intent::ACTIVE))
            .filter(Column::NextAttemptAtUnix.lte(now))
            .filter(
                Column::ClaimExpiresAtUnix
                    .is_null()
                    .or(Column::ClaimExpiresAtUnix.lte(now)),
            );
        let rows = query
            .order_by_asc(Column::NextAttemptAtUnix)
            .order_by_asc(Column::CreatedAtUnix)
            .order_by_asc(Column::Id)
            .limit(command.limit)
            .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
            .all(&tx)
            .await?;
        let mut claimed = Vec::with_capacity(rows.len());
        for row in rows {
            let repo = entities::repository::Entity::find_by_id(&row.repo_id)
                .one(&tx)
                .await?
                .ok_or_else(|| {
                    PostgresError::internal_message("auto-merge repository is missing")
                })?;
            let claim_token = generate_id(GeneratedIdKind::RequestAutoMergeClaim)?;
            let intent = row.try_into_domain()?;
            let attempt = row
                .attempt
                .checked_add(1)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| PostgresError::internal_message("auto-merge attempt overflow"))?;
            let mut update = row.into_active_model();
            update.claim_token = Set(Some(claim_token.clone()));
            update.claim_expires_at_unix = Set(Some(lease_expires));
            update.next_attempt_at_unix = Set(lease_expires);
            update.attempt = Set(i32::try_from(attempt).map_err(PostgresError::internal)?);
            update.update(&tx).await?;
            claimed.push(ClaimedRequestAutoMerge {
                intent,
                claim_token,
                claim_expires_at_unix: command.lease_expires_at_unix,
                attempt,
                owner: repo.owner_handle,
                name: repo.name,
            });
        }
        tx.commit().await?;
        Ok(claimed)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "make_request_auto_merge_due"))]
    pub async fn make_request_auto_merge_due(&self, request_id: &str) -> Result<(), PostgresError> {
        make_auto_merge_due(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "release_request_auto_merge_claim"))]
    pub async fn release_request_auto_merge_claim(
        &self,
        command: ReleaseRequestAutoMergeClaimCommand,
    ) -> Result<bool, PostgresError> {
        use entities::request_auto_merge_intent::{Column, Entity};
        if command.next_attempt_at_unix < command.now_unix {
            return Err(PostgresError::invalid_input(
                "auto-merge next attempt cannot predate release",
            ));
        }
        let next = command
            .next_attempt_at_unix
            .to_i64("auto-merge next attempt time")?;
        let reset_attempt = command.last_error.is_none();
        let mut update = Entity::update_many()
            .col_expr(Column::ClaimToken, Expr::value(Option::<String>::None))
            .col_expr(Column::ClaimExpiresAtUnix, Expr::value(Option::<i64>::None))
            .col_expr(
                Column::NextAttemptAtUnix,
                Func::least([Expr::col(Column::NextAttemptAtUnix), Expr::value(next)]).into(),
            )
            .col_expr(Column::LastError, Expr::value(command.last_error));
        if reset_attempt {
            update = update.col_expr(Column::Attempt, Expr::value(0));
        }
        let result = update
            .filter(Column::Id.eq(command.intent_id))
            .filter(Column::Status.eq(entities::request_auto_merge_intent::ACTIVE))
            .filter(Column::ClaimToken.eq(command.claim_token))
            .exec(self.db.as_ref())
            .await?;
        Ok(result.rows_affected == 1)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "stop_claimed_request_auto_merge"))]
    pub async fn stop_claimed_request_auto_merge(
        &self,
        command: StopClaimedRequestAutoMergeCommand,
    ) -> Result<Option<RequestAutoMergeMutation>, PostgresError> {
        let observed = entities::request_auto_merge_intent::Entity::find_by_id(&command.intent_id)
            .one(self.db.as_ref())
            .await?;
        let Some(observed) = observed else {
            return Ok(None);
        };
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "request", &observed.request_id).await?;
        let row = entities::request_auto_merge_intent::Entity::find_by_id(&command.intent_id)
            .lock_exclusive()
            .one(&tx)
            .await?;
        let Some(row) = row.filter(|row| {
            row.status == entities::request_auto_merge_intent::ACTIVE
                && row.claim_token.as_deref() == Some(command.claim_token.as_str())
                && row
                    .claim_expires_at_unix
                    .is_some_and(|expires| expires >= command.now_unix as i64)
        }) else {
            return Ok(None);
        };
        let request = request_by_id(&tx, &row.request_id)
            .await?
            .ok_or_else(|| PostgresError::internal_message("auto-merge request is missing"))?;
        let intent = row.try_into_domain()?;
        let mutation = stop_request_auto_merge(
            &request,
            &intent,
            command.reason,
            command.event_id,
            command.now_unix,
        )?;
        persist_existing_auto_merge_mutation(&tx, row, &mutation).await?;
        tx.commit().await?;
        Ok(Some(mutation))
    }
}

pub(super) struct StoredIntent {
    pub model: entities::request_auto_merge_intent::Model,
    pub intent: RequestAutoMergeIntent,
}

impl StoredIntent {
    pub(super) fn from_model(
        model: entities::request_auto_merge_intent::Model,
    ) -> Result<Self, PostgresError> {
        Ok(Self {
            intent: model.try_into_domain()?,
            model,
        })
    }
}

pub(super) async fn lock_active_intent_for_request(
    tx: &DatabaseTransaction,
    request_id: &str,
) -> Result<Option<StoredIntent>, PostgresError> {
    use entities::request_auto_merge_intent::{Column, Entity};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .filter(Column::Status.eq(entities::request_auto_merge_intent::ACTIVE))
        .lock_exclusive()
        .one(tx)
        .await?
        .map(StoredIntent::from_model)
        .transpose()
}

pub(super) async fn make_auto_merge_due(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "UPDATE scope_request_auto_merge_intents SET next_attempt_at_unix = 0
          WHERE request_id = $1 AND status = 'Active'",
        [request_id.into()],
    )
    .await
}

pub(super) async fn requests_waiting_to_merge_for(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    actor_user_id: &str,
) -> Result<Vec<Request>, PostgresError> {
    use entities::request_auto_merge_intent::{ACTIVE, Column, Entity};
    let active = Entity::find()
        .select_only()
        .column(Column::RequestId)
        .filter(Column::RepoId.eq(repo_id))
        .filter(Column::ActorUserId.eq(actor_user_id))
        .filter(Column::Status.eq(ACTIVE))
        .into_query();
    entities::request::Entity::find()
        .filter(entities::request::Column::Id.in_subquery(active))
        .order_by_asc(entities::request::Column::Id)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request::Model::try_into_domain)
        .collect()
}

pub(super) async fn stop_auto_merges_for_revoked_actor(
    tx: &DatabaseTransaction,
    repo_id: &str,
    actor_user_id: &str,
    now_unix: u64,
) -> Result<Vec<StoppedAutoMergeIntent>, PostgresError> {
    use entities::request_auto_merge_intent::{Column, Entity};
    let mut stopped = Vec::new();
    let mut rows = Entity::find()
        .filter(Column::RepoId.eq(repo_id))
        .filter(Column::ActorUserId.eq(actor_user_id))
        .filter(Column::Status.eq(entities::request_auto_merge_intent::ACTIVE))
        .order_by_asc(Column::RequestId)
        .all(tx)
        .await?;
    for observed in rows.drain(..) {
        acquire_aggregate_lock(tx, "request", &observed.request_id).await?;
        let Some(stored) = Entity::find_by_id(&observed.id)
            .lock_exclusive()
            .one(tx)
            .await?
            .filter(|row| row.status == entities::request_auto_merge_intent::ACTIVE)
        else {
            continue;
        };
        let intent = stored.try_into_domain()?;
        let request = request_by_id(tx, &intent.request_id)
            .await?
            .ok_or_else(|| PostgresError::internal_message("auto-merge request is missing"))?;
        let transition_time = std::cmp::max(
            std::cmp::max(now_unix, request.updated_at_unix),
            intent.updated_at_unix,
        );
        let mutation = stop_request_auto_merge(
            &request,
            &intent,
            RequestAutoMergeStopReason::AccessRevoked,
            automatic_event_id("stopped", &intent.id),
            transition_time,
        )?;
        persist_auto_merge_stop(tx, stored, &mutation, &mut stopped).await?;
    }
    Ok(stopped)
}

pub(super) async fn persist_new_auto_merge_mutation(
    tx: &DatabaseTransaction,
    mutation: &RequestAutoMergeMutation,
) -> Result<(), PostgresError> {
    save_request_row(tx, &mutation.request).await?;
    insert_request_event_row(tx, &mutation.event).await?;
    entities::request_auto_merge_intent::Model::from_domain(
        &mutation.intent,
        mutation.event.position,
    )?
    .into_active_model()
    .insert(tx)
    .await?;
    Ok(())
}

pub(super) async fn persist_existing_auto_merge_mutation(
    tx: &DatabaseTransaction,
    stored: entities::request_auto_merge_intent::Model,
    mutation: &RequestAutoMergeMutation,
) -> Result<(), PostgresError> {
    save_request_row(tx, &mutation.request).await?;
    insert_request_event_row(tx, &mutation.event).await?;
    stored.with_transition(&mutation.intent)?.update(tx).await?;
    Ok(())
}

pub(super) async fn persist_auto_merge_stop(
    tx: &DatabaseTransaction,
    stored: entities::request_auto_merge_intent::Model,
    mutation: &RequestAutoMergeMutation,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    persist_existing_auto_merge_mutation(tx, stored, mutation).await?;
    stopped.extend(mutation.stopped());
    Ok(())
}

pub(super) use scope_domain::requests::request_auto_merge_event_id as automatic_event_id;

pub(super) async fn latest_intent<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<RequestAutoMergeIntent>, PostgresError> {
    use entities::request_auto_merge_intent::{Column, Entity};
    Entity::find()
        .filter(Column::RequestId.eq(request_id))
        .order_by_desc(Column::CreatedPosition)
        .order_by_desc(Column::CreatedAtUnix)
        .order_by_desc(Column::Id)
        .one(conn)
        .await?
        .map(|row| row.try_into_domain())
        .transpose()
}
