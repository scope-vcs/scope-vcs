use super::{
    RequestStore, acquire_aggregate_lock, entities,
    generated_ids::{GeneratedIdKind, generate_id},
    integer_columns::optional_i64_to_u64,
    request_access::request_actor,
    request_lifecycle_effects::persist_lifecycle_mutation,
    request_rows::request_by_id,
};
use crate::error::PostgresError;
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        CloseResolvedRequestInput, EditRequestLinksInput, LinkedRequest, NAMED_REQUEST_NOT_FOUND,
        NamedRequest, Request, RequestActor, RequestLink, RequestLinksMutation, RequestState,
        ResolvingRequestSummary, StoredRequestLinks, can_close_resolved_by_merge,
        close_request_resolved_by_merge, edit_request_links, ensure_named_requests_within_limit,
    },
    views::{ViewId, Views},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DbErr, EntityTrait,
    IntoActiveModel, QueryFilter, QuerySelect, SqlErr, Statement,
};
use std::collections::BTreeSet;

const NAMED_REQUEST_KEYS: [&str; 2] = [
    "fk_scope_request_links_resolved",
    "fk_scope_requests_close_named_request",
];

pub(super) fn named_request_gone(error: DbErr) -> PostgresError {
    match error.sql_err() {
        Some(SqlErr::ForeignKeyConstraintViolation(violation))
            if NAMED_REQUEST_KEYS.iter().any(|key| violation.contains(key)) =>
        {
            PostgresError::not_found(NAMED_REQUEST_NOT_FOUND)
        }
        _ => PostgresError::internal(error),
    }
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "edit_request_links"))]
    pub async fn edit_request_links(
        &self,
        request_id: &str,
        actor_user_id: &str,
        resolve: &[String],
        stop_resolving: &[String],
        now_unix: u64,
    ) -> Result<RequestLinksMutation, PostgresError> {
        let tx = self.begin_request(request_id, actor_user_id).await?;
        let mutation = edit_request_links(
            tx.request(),
            tx.actor(),
            &tx.resolves().await?,
            EditRequestLinksInput {
                actor_user_id: actor_user_id.to_string(),
                resolve: tx.named_requests(resolve).await?,
                stop_resolving: tx.named_requests(stop_resolving).await?,
                now_unix,
            },
        )?;
        tx.save_links(&mutation).await?;
        tx.commit().await?;
        Ok(mutation)
    }
}

pub(super) async fn named_requests<C: ConnectionTrait>(
    conn: &C,
    repository: &RepositoryAccessContext,
    request_ids: &[String],
    actor_user_id: &str,
) -> Result<Vec<NamedRequest>, PostgresError> {
    ensure_named_requests_within_limit(request_ids.len())?;
    let mut named = Vec::with_capacity(request_ids.len());
    for request_id in request_ids {
        let request = request_by_id(conn, request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found(NAMED_REQUEST_NOT_FOUND))?;
        let actor = request_actor(conn, repository, &request, actor_user_id).await?;
        named.push(NamedRequest::seen_by_actor(&request, actor, actor_user_id)?);
    }
    Ok(named)
}

pub(super) async fn link_started_request<C: ConnectionTrait>(
    conn: &C,
    repository: &RepositoryAccessContext,
    request: &Request,
    actor_user_id: &str,
    resolves: &[String],
) -> Result<(), PostgresError> {
    if resolves.is_empty() {
        return Ok(());
    }
    let mutation = edit_request_links(
        request,
        RequestActor {
            access: &repository.access,
            is_invitee: false,
            views: &repository.views,
        },
        &[],
        EditRequestLinksInput {
            actor_user_id: actor_user_id.to_string(),
            resolve: named_requests(conn, repository, resolves, actor_user_id).await?,
            stop_resolving: Vec::new(),
            now_unix: request.created_at_unix,
        },
    )?;
    save_links(conn, &mutation).await
}

pub(super) async fn resolves<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Vec<RequestLink>, PostgresError> {
    links(
        conn,
        Condition::all().add(entities::request_link::Column::ResolvingRequestId.eq(request_id)),
    )
    .await
}

pub(super) async fn close_requests_resolved_by_merge(
    tx: &sea_orm::DatabaseTransaction,
    merged: &Request,
    views: &Views,
    now_unix: u64,
) -> Result<(), PostgresError> {
    for link in resolves(tx, &merged.id).await? {
        acquire_aggregate_lock(tx, "request", &link.resolved_request_id).await?;
        let Some(resolved) = request_by_id(tx, &link.resolved_request_id).await? else {
            continue;
        };
        if !can_close_resolved_by_merge(&resolved, merged, views) {
            continue;
        }
        let resolving = resolving_request_summaries(tx, &resolved.id).await?;
        let closed = close_request_resolved_by_merge(
            resolved,
            &resolving,
            views,
            CloseResolvedRequestInput {
                merged_request_id: merged.id.clone(),
                event_id: generate_id(GeneratedIdKind::RequestResolvedEvent)?,
                event_id_exists: false,
                now_unix,
            },
        )?;
        if let Some(closed) = closed {
            persist_lifecycle_mutation(tx, &closed.request, std::slice::from_ref(&closed.event))
                .await?;
        }
    }
    Ok(())
}

async fn resolving_request_summaries<C: ConnectionTrait>(
    conn: &C,
    resolved_request_id: &str,
) -> Result<Vec<ResolvingRequestSummary>, PostgresError> {
    let rows = conn
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT r.id, r.repo_id, r.audience, r.ask_number, r.submitted_at_unix,
                    r.closed_at_unix, r.merged_at_unix, r.merged_by_user_id
             FROM scope_request_links l
             JOIN scope_requests r ON r.id = l.resolving_request_id
             WHERE l.resolved_request_id = $1",
            [resolved_request_id.into()],
        ))
        .await?;
    rows.into_iter()
        .map(|row| {
            let id: String = row.try_get("", "id")?;
            let repo_id: String = row.try_get("", "repo_id")?;
            let audience: String = row.try_get("", "audience")?;
            let ask_number: Option<i64> = row.try_get("", "ask_number")?;
            let submitted_at_unix: Option<i64> = row.try_get("", "submitted_at_unix")?;
            let closed_at_unix: Option<i64> = row.try_get("", "closed_at_unix")?;
            let merged_at_unix: Option<i64> = row.try_get("", "merged_at_unix")?;
            let merged_by_user_id: Option<String> = row.try_get("", "merged_by_user_id")?;
            let state = RequestState::from_timestamps(
                optional_i64_to_u64(merged_at_unix, "request merged time")?,
                optional_i64_to_u64(closed_at_unix, "request closed time")?,
                optional_i64_to_u64(submitted_at_unix, "request submitted time")?,
                ask_number.is_some(),
            );
            Ok(ResolvingRequestSummary {
                id,
                repo_id,
                view: ViewId::parse(&audience).map_err(PostgresError::internal)?,
                state,
                merged_by_user_id,
            })
        })
        .collect()
}

async fn links<C: ConnectionTrait>(
    conn: &C,
    condition: Condition,
) -> Result<Vec<RequestLink>, PostgresError> {
    entities::request_link::Entity::find()
        .filter(condition)
        .all(conn)
        .await?
        .into_iter()
        .map(entities::request_link::Model::try_into_domain)
        .collect()
}

pub(super) async fn save_links<C: ConnectionTrait>(
    conn: &C,
    mutation: &RequestLinksMutation,
) -> Result<(), PostgresError> {
    for link in &mutation.removed {
        entities::request_link::Entity::delete_by_id((
            link.resolving_request_id.clone(),
            link.resolved_request_id.clone(),
        ))
        .exec(conn)
        .await?;
    }
    for link in &mutation.added {
        entities::request_link::Model::from_domain(link)?
            .into_active_model()
            .insert(conn)
            .await
            .map_err(named_request_gone)?;
    }
    Ok(())
}

pub(super) async fn stored_links<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
    viewer_user_id: Option<&str>,
) -> Result<StoredRequestLinks, PostgresError> {
    let links = links(
        conn,
        Condition::any()
            .add(entities::request_link::Column::ResolvingRequestId.eq(&request.id))
            .add(entities::request_link::Column::ResolvedRequestId.eq(&request.id)),
    )
    .await?;
    let linked_ids = links
        .iter()
        .flat_map(|link| [&link.resolving_request_id, &link.resolved_request_id])
        .map(String::as_str)
        .chain(request.close_named_request_id())
        .filter(|id| *id != request.id)
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    if linked_ids.is_empty() {
        return Ok(StoredRequestLinks::default());
    }
    let invited = match viewer_user_id {
        Some(viewer_user_id) => entities::request_invitee::Entity::find()
            .select_only()
            .column(entities::request_invitee::Column::RequestId)
            .filter(entities::request_invitee::Column::RequestId.is_in(linked_ids.iter().cloned()))
            .filter(entities::request_invitee::Column::UserId.eq(viewer_user_id))
            .into_tuple::<String>()
            .all(conn)
            .await?
            .into_iter()
            .collect(),
        None => BTreeSet::new(),
    };
    let requests = entities::request::Entity::find()
        .filter(entities::request::Column::Id.is_in(linked_ids))
        .all(conn)
        .await?
        .into_iter()
        .map(|model| {
            let request = model.try_into_domain()?;
            Ok(LinkedRequest {
                viewer_is_invitee: invited.contains(&request.id),
                request,
            })
        })
        .collect::<Result<_, PostgresError>>()?;
    Ok(StoredRequestLinks { links, requests })
}

#[cfg(test)]
mod tests;
