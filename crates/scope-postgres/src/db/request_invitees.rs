use super::{
    RequestStore, entities,
    request_access::{ensure_user_exists, lock_request_repository, request_actor},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, TransactionTrait,
};
use std::collections::BTreeMap;
use {
    crate::error::PostgresError,
    scope_domain::{
        account::UserAccount,
        requests::{
            AddRequestInviteeInput, LeaveRequestInput, RemoveRequestInviteeInput, RequestInvitee,
            add_request_invitee as add_invitee, leave_request,
            remove_request_invitee as remove_invitee,
        },
    },
};

mod branch_mutable;
mod git_fetch;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestInviteeRead {
    pub invitee: RequestInvitee,
    pub user: UserAccount,
}

#[derive(Clone, Debug)]
pub struct AddRequestInviteeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub target_handle: String,
    pub now_unix: u64,
}

#[derive(Clone, Debug)]
pub struct RemoveRequestInviteeCommand {
    pub request_id: String,
    pub actor_user_id: String,
    pub target_handle: String,
}

#[derive(Clone, Debug)]
pub struct LeaveRequestCommand {
    pub request_id: String,
    pub actor_user_id: String,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_invitees"))]
    pub async fn request_invitees(
        &self,
        request_id: &str,
    ) -> Result<Vec<RequestInviteeRead>, PostgresError> {
        request_invitee_reads(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_is_invitee"))]
    pub async fn request_is_invitee(
        &self,
        request_id: &str,
        user_id: &str,
    ) -> Result<bool, PostgresError> {
        request_is_invitee(self.db.as_ref(), request_id, user_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "add_request_invitee"))]
    pub async fn add_request_invitee(
        &self,
        command: AddRequestInviteeCommand,
    ) -> Result<RequestInviteeRead, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let actor = request_actor(&tx, &repo, &request, &command.actor_user_id).await?;
        ensure_exact_visibility(actor.policy(&request, &command.actor_user_id).exact_visible)?;
        let target = user_by_exact_handle(&tx, &command.target_handle)
            .await?
            .ok_or_else(|| PostgresError::not_found("user not found"))?;
        let invitees = request_invitee_map(&tx, &request.id).await?;
        let invitee = add_invitee(
            &request,
            invitees.contains_key(&target.id),
            invitees.len(),
            AddRequestInviteeInput {
                actor_user_id: command.actor_user_id,
                target_user_id: target.id.clone(),
                target_is_maintainer: super::request_access::repo_by_id(
                    &tx,
                    &repo.record.id,
                    &target.id,
                )
                .await?
                .access
                .is_maintainer(),
                now_unix: command.now_unix,
            },
            actor,
        )?;
        insert_request_invitee(&tx, &invitee).await?;
        tx.commit().await?;
        Ok(RequestInviteeRead {
            invitee,
            user: target,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "remove_request_invitee"))]
    pub async fn remove_request_invitee(
        &self,
        command: RemoveRequestInviteeCommand,
    ) -> Result<RequestInviteeRead, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        ensure_user_exists(&tx, &command.actor_user_id).await?;
        let actor = request_actor(&tx, &repo, &request, &command.actor_user_id).await?;
        ensure_exact_visibility(actor.policy(&request, &command.actor_user_id).exact_visible)?;
        let target = user_by_exact_handle(&tx, &command.target_handle)
            .await?
            .ok_or_else(|| PostgresError::not_found("user not found"))?;
        let invitees = request_invitee_map(&tx, &request.id).await?;
        let invitee = remove_invitee(
            &request,
            invitees.get(&target.id).cloned(),
            RemoveRequestInviteeInput {
                actor_user_id: command.actor_user_id,
                target_user_id: target.id.clone(),
            },
            actor,
        )?;
        delete_request_invitee(&tx, &invitee.request_id, &invitee.user_id).await?;
        tx.commit().await?;
        Ok(RequestInviteeRead {
            invitee,
            user: target,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "leave_request"))]
    pub async fn leave_request(
        &self,
        command: LeaveRequestCommand,
    ) -> Result<RequestInviteeRead, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &command.request_id, &command.actor_user_id).await?;
        let user = user_by_id(&tx, &command.actor_user_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("user not found"))?;
        let actor = request_actor(&tx, &repo, &request, &command.actor_user_id).await?;
        ensure_exact_visibility(actor.policy(&request, &command.actor_user_id).exact_visible)?;
        let invitees = request_invitee_map(&tx, &request.id).await?;
        let invitee = leave_request(
            &request,
            invitees.get(&command.actor_user_id).cloned(),
            LeaveRequestInput {
                actor_user_id: command.actor_user_id,
            },
            actor,
        )?;
        delete_request_invitee(&tx, &invitee.request_id, &invitee.user_id).await?;
        tx.commit().await?;
        Ok(RequestInviteeRead { invitee, user })
    }
}

fn ensure_exact_visibility(visible: bool) -> Result<(), PostgresError> {
    if visible {
        Ok(())
    } else {
        Err(PostgresError::not_found("request not found"))
    }
}

pub(super) async fn request_invitee_map<C>(
    conn: &C,
    request_id: &str,
) -> Result<BTreeMap<String, RequestInvitee>, PostgresError>
where
    C: ConnectionTrait,
{
    Ok(entities::request_invitee::Entity::find()
        .filter(entities::request_invitee::Column::RequestId.eq(request_id.to_string()))
        .order_by_asc(entities::request_invitee::Column::UserId)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_invitee::Model::try_into_domain)
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|invitee| (invitee.user_id.clone(), invitee))
        .collect())
}

pub(super) async fn request_is_invitee<C>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<bool, PostgresError>
where
    C: ConnectionTrait,
{
    entities::request_invitee::Entity::find_by_id((request_id.to_string(), user_id.to_string()))
        .one(conn)
        .await
        .map(|row| row.is_some())
        .map_err(PostgresError::internal)
}

pub(super) async fn delete_request_invitees<C>(
    conn: &C,
    request_id: &str,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    entities::request_invitee::Entity::delete_many()
        .filter(entities::request_invitee::Column::RequestId.eq(request_id.to_string()))
        .exec(conn)
        .await?;
    Ok(())
}

pub(super) async fn user_by_exact_handle<C>(
    conn: &C,
    handle: &str,
) -> Result<Option<UserAccount>, PostgresError>
where
    C: ConnectionTrait,
{
    Ok(entities::user::Entity::find()
        .filter(entities::user::Column::Handle.eq(handle.to_string()))
        .one(conn)
        .await?
        .map(entities::user::Model::into_domain))
}

async fn user_by_id<C>(conn: &C, user_id: &str) -> Result<Option<UserAccount>, PostgresError>
where
    C: ConnectionTrait,
{
    Ok(entities::user::Entity::find_by_id(user_id.to_string())
        .one(conn)
        .await?
        .map(entities::user::Model::into_domain))
}

pub(super) async fn request_invitee_reads<C>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestInviteeRead>, PostgresError>
where
    C: ConnectionTrait,
{
    let invitees = request_invitee_map(conn, request_id).await?;
    if invitees.is_empty() {
        return Ok(Vec::new());
    }
    let users = super::auth::load_users_by_ids(conn, invitees.keys().cloned()).await?;
    let mut reads = invitees
        .into_values()
        .map(|invitee| {
            let user = users.get(&invitee.user_id).cloned().ok_or_else(|| {
                PostgresError::internal_message("request invitee user row is missing")
            })?;
            Ok(RequestInviteeRead { invitee, user })
        })
        .collect::<Result<Vec<_>, PostgresError>>()?;
    reads.sort_by(|left, right| {
        left.user
            .handle
            .cmp(&right.user.handle)
            .then_with(|| left.user.id.cmp(&right.user.id))
    });
    Ok(reads)
}

async fn insert_request_invitee<C>(conn: &C, invitee: &RequestInvitee) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    entities::request_invitee::Model::from_domain(invitee)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

async fn delete_request_invitee<C>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<(), PostgresError>
where
    C: ConnectionTrait,
{
    let result = entities::request_invitee::Entity::delete_by_id((
        request_id.to_string(),
        user_id.to_string(),
    ))
    .exec(conn)
    .await?;
    if result.rows_affected == 1 {
        Ok(())
    } else {
        Err(PostgresError::internal_message(
            "request invitee row disappeared during mutation",
        ))
    }
}
