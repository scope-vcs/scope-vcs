use super::{
    RequestStore, entities,
    request_access::{ensure_user_exists, lock_request_repository, request_actor},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult,
    IntoActiveModel, Iterable, QueryFilter, QueryOrder, QuerySelect, Select, TransactionTrait,
    sea_query::{Expr, SimpleExpr},
};
use std::collections::{BTreeMap, BTreeSet};
use {
    crate::error::PostgresError,
    scope_domain::{
        account::UserAccount,
        repository::access::RepositoryAccessContext,
        requests::{
            AddRequestInviteeInput, GitFetchCandidates, LeaveRequestInput,
            REQUEST_BRANCH_MUTABLE_STATES, RemoveRequestInviteeInput, Request, RequestInvitee,
            RequestPolicyDecision, RequestState, RequestViewer, add_request_invitee as add_invitee,
            leave_request, remove_request_invitee as remove_invitee, request_policy,
        },
    },
};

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

pub(super) async fn request_invitee_map<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<BTreeMap<String, RequestInvitee>, PostgresError> {
    use entities::request_invitee::{Column, Entity, Model};
    Ok(Entity::find()
        .filter(Column::RequestId.eq(request_id.to_string()))
        .order_by_asc(Column::UserId)
        .all(conn)
        .await?
        .into_iter()
        .map(Model::try_into_domain)
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|invitee| (invitee.user_id.clone(), invitee))
        .collect())
}

pub(super) async fn request_is_invitee<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<bool, PostgresError> {
    entities::request_invitee::Entity::find_by_id((request_id.to_string(), user_id.to_string()))
        .one(conn)
        .await
        .map(|row| row.is_some())
        .map_err(PostgresError::from)
}

pub(super) async fn delete_request_invitees<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<(), PostgresError> {
    entities::request_invitee::Entity::delete_many()
        .filter(entities::request_invitee::Column::RequestId.eq(request_id.to_string()))
        .exec(conn)
        .await?;
    Ok(())
}

pub(super) async fn user_by_exact_handle<C: ConnectionTrait>(
    conn: &C,
    handle: &str,
) -> Result<Option<UserAccount>, PostgresError> {
    use entities::user::{Column, Entity, Model};
    Ok(Entity::find()
        .filter(Column::Handle.eq(handle.to_string()))
        .one(conn)
        .await?
        .map(Model::into_domain))
}

async fn user_by_id<C: ConnectionTrait>(
    conn: &C,
    user_id: &str,
) -> Result<Option<UserAccount>, PostgresError> {
    Ok(entities::user::Entity::find_by_id(user_id.to_string())
        .one(conn)
        .await?
        .map(entities::user::Model::into_domain))
}

pub(super) async fn request_invitee_reads<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestInviteeRead>, PostgresError> {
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

async fn insert_request_invitee<C: ConnectionTrait>(
    conn: &C,
    invitee: &RequestInvitee,
) -> Result<(), PostgresError> {
    entities::request_invitee::Model::from_domain(invitee)?
        .into_active_model()
        .insert(conn)
        .await?;
    Ok(())
}

async fn delete_request_invitee<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    user_id: &str,
) -> Result<(), PostgresError> {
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

#[derive(FromQueryResult)]
struct RequestWithInviteeRow {
    #[sea_orm(nested)]
    request: entities::request::Model,
    is_invitee: bool,
}

fn is_invitee(user_id: &str) -> SimpleExpr {
    Expr::cust_with_values(
        "EXISTS (SELECT 1 FROM scope_request_invitees i
         WHERE i.request_id = scope_requests.id AND i.user_id = $1)",
        [user_id],
    )
}

async fn requests_with_invitee_status<C: ConnectionTrait>(
    conn: &C,
    query: Select<entities::request::Entity>,
    invitee: SimpleExpr,
) -> Result<Vec<(Request, bool)>, PostgresError> {
    query
        .column_as(invitee, "is_invitee")
        .into_model::<RequestWithInviteeRow>()
        .all(conn)
        .await?
        .into_iter()
        .map(|row| Ok((row.request.try_into_domain()?, row.is_invitee)))
        .collect()
}

pub(super) async fn request_policies<C: ConnectionTrait>(
    conn: &C,
    repo: &RepositoryAccessContext,
    request_ids: &BTreeSet<String>,
    viewer_user_id: Option<&str>,
) -> Result<BTreeMap<String, RequestPolicyDecision>, PostgresError> {
    use entities::request::{Column, Entity};
    if request_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let without_long_text = Entity::find()
        .select_only()
        .columns(Column::iter().filter(|column| {
            !matches!(
                column,
                Column::DescriptionMarkdown | Column::AskTextMarkdown
            )
        }))
        .column_as(
            Expr::cust("left(scope_requests.description_markdown, 0)"),
            "description_markdown",
        )
        .column_as(
            Expr::cust("left(scope_requests.ask_text_markdown, 0)"),
            "ask_text_markdown",
        )
        .filter(Expr::cust_with_values(
            "scope_requests.id = ANY($1::text[])",
            [request_ids.iter().cloned().collect::<Vec<_>>()],
        ));
    let invitee = viewer_user_id.map_or_else(|| Expr::val(false), is_invitee);
    Ok(
        requests_with_invitee_status(conn, without_long_text, invitee)
            .await?
            .into_iter()
            .map(|(request, is_invitee)| {
                let viewer = RequestViewer::new(repo.access.clone(), viewer_user_id, is_invitee);
                let policy = request_policy(&request, viewer, &repo.views);
                (request.id, policy)
            })
            .collect(),
    )
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_policies"))]
    pub async fn request_policies(
        &self,
        repo: &RepositoryAccessContext,
        request_ids: &BTreeSet<String>,
        viewer_user_id: Option<&str>,
    ) -> Result<BTreeMap<String, RequestPolicyDecision>, PostgresError> {
        request_policies(self.db.as_ref(), repo, request_ids, viewer_user_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "branch_mutable_requests_with_invitee_status"))]
    pub async fn branch_mutable_requests_with_invitee_status(
        &self,
        repository_id: &str,
        actor_user_id: &str,
    ) -> Result<Vec<(Request, bool)>, PostgresError> {
        use entities::request::{Column, Entity};
        let lifecycle = REQUEST_BRANCH_MUTABLE_STATES
            .into_iter()
            .fold(Condition::any(), |condition, state| {
                condition.add(request_state_condition(state))
            });
        let query = Entity::find()
            .filter(Column::RepoId.eq(repository_id))
            .filter(lifecycle)
            .order_by_asc(Column::Id);
        requests_with_invitee_status(self.db.as_ref(), query, is_invitee(actor_user_id)).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_fetch_requests"))]
    pub async fn git_fetch_requests(
        &self,
        repository_id: &str,
        viewer_user_id: Option<&str>,
        candidates: &GitFetchCandidates,
        advertised_request_ids: &[String],
    ) -> Result<Vec<(Request, bool)>, PostgresError> {
        use entities::request::Column;
        let invitee = viewer_user_id.map_or_else(|| Expr::val(false), is_invitee);
        let own = match viewer_user_id {
            Some(user) => Condition::any()
                .add(Column::AuthorUserId.eq(user))
                .add(invitee.clone()),
            None => Condition::all().add(Expr::val(false)),
        };
        let selected = match candidates {
            GitFetchCandidates::Every => Condition::all(),
            GitFetchCandidates::Listing {
                own_name_prefixes,
                names,
            } => Condition::any()
                .add(Column::Name.is_in(names.iter().cloned()))
                .add(match own_name_prefixes {
                    None => own,
                    Some(prefixes) => Condition::all().add(own).add(name_has_any_prefix(prefixes)),
                }),
            GitFetchCandidates::Heads(heads) => {
                Condition::any().add(Column::HeadOid.is_in(heads.iter().cloned()))
            }
        };
        let query = entities::request::Entity::find()
            .filter(Column::RepoId.eq(repository_id))
            .filter(Column::MergedAtUnix.is_null())
            .filter(Column::ClosedAtUnix.is_null())
            .filter(
                Condition::any()
                    .add(selected)
                    .add(Column::Id.is_in(advertised_request_ids.iter().cloned())),
            )
            .order_by_asc(Column::Name);
        requests_with_invitee_status(self.db.as_ref(), query, invitee).await
    }
}

fn name_has_any_prefix(prefixes: &BTreeSet<String>) -> SimpleExpr {
    Expr::cust_with_values(
        "EXISTS (SELECT 1 FROM unnest($1::text[]) prefix
         WHERE starts_with(scope_requests.name, prefix))",
        [prefixes.iter().cloned().collect::<Vec<_>>()],
    )
}

fn request_state_condition(state: RequestState) -> Condition {
    use entities::request::Column;
    match state {
        RequestState::Asked | RequestState::Draft => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::SubmittedAtUnix.is_null())
            .add(if state == RequestState::Asked {
                Column::AskNumber.is_not_null()
            } else {
                Column::AskNumber.is_null()
            }),
        RequestState::Open => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::SubmittedAtUnix.is_not_null()),
        RequestState::Closed => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_not_null()),
        RequestState::Merged => Condition::all().add(Column::MergedAtUnix.is_not_null()),
    }
}
