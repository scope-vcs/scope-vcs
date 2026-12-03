use super::{
    acquire_aggregate_lock, entities, repository_access::repository_access,
    request_rows::request_by_id,
};
use crate::db::locks::{RepositoryLock, lock_repository};
use sea_orm::EntityTrait;
use {
    crate::error::PostgresError,
    scope_domain::{
        repository::access::RepositoryActor,
        repository::{RepoLifecycleState, access::RepositoryAccessContext},
        requests::{
            Request, RequestActor, RequestActorRole, RequestPolicyDecision, StartRequestInput,
        },
    },
};

pub(super) fn authorize_start_request(
    repo: &RepositoryAccessContext,
    mut input: StartRequestInput,
) -> Result<StartRequestInput, PostgresError> {
    let author_role = match repo.access.actor {
        RepositoryActor::Owner => RequestActorRole::Owner,
        RepositoryActor::Member => RequestActorRole::Member,
        RepositoryActor::Public => {
            if repo.record.lifecycle_state != RepoLifecycleState::Ready {
                return Err(PostgresError::permission_denied(
                    "ready repository required",
                ));
            }
            if let Some(anyone) = repo.views.anyone() {
                input.view = anyone.clone();
            }
            RequestActorRole::Public
        }
    };
    input.author_role = author_role;
    input.author_view = repo.access.required_reader_view()?.clone();
    Ok(input)
}

pub(super) async fn request_policy_for_user<C>(
    conn: &C,
    repo: &RepositoryAccessContext,
    request: &Request,
    user_id: &str,
) -> Result<RequestPolicyDecision, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    Ok(request_actor(conn, repo, request, user_id)
        .await?
        .policy(request, user_id))
}

pub(super) async fn request_actor<'a, C>(
    conn: &C,
    repo: &'a RepositoryAccessContext,
    request: &Request,
    user_id: &str,
) -> Result<RequestActor<'a>, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    Ok(RequestActor {
        access: &repo.access,
        is_invitee: super::request_invitees::request_is_invitee(conn, &request.id, user_id).await?,
        views: &repo.views,
    })
}

pub(super) async fn ensure_user_exists<C>(conn: &C, user_id: &str) -> Result<(), PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    if entities::user::Entity::find_by_id(user_id.to_string())
        .one(conn)
        .await?
        .is_some()
    {
        Ok(())
    } else {
        Err(PostgresError::not_found("user not found"))
    }
}

pub(super) async fn repo_by_id<C>(
    conn: &C,
    repo_id: &str,
    user_id: &str,
) -> Result<RepositoryAccessContext, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    repository_access(conn, repo_id, Some(user_id))
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))
}

pub(super) async fn lock_request_repository(
    conn: &sea_orm::DatabaseTransaction,
    request_id: &str,
    user_id: &str,
) -> Result<(RepositoryAccessContext, Request), PostgresError> {
    let observed = request_by_id(conn, request_id)
        .await?
        .ok_or_else(|| PostgresError::not_found("request not found"))?;
    lock_repository(conn, &observed.repo_id, RepositoryLock::Work).await?;
    acquire_aggregate_lock(conn, "request", request_id).await?;
    let request = request_by_id(conn, request_id)
        .await?
        .filter(|request| request.repo_id == observed.repo_id)
        .ok_or_else(|| PostgresError::not_found("request not found"))?;
    let repo = repo_by_id(conn, &request.repo_id, user_id).await?;
    Ok((repo, request))
}
