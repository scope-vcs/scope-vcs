use crate::{
    db::{
        entities::request::{Column, Entity},
        generated_ids::{GeneratedIdKind, generate_id},
        request_approaches::member_ids,
        request_auto_merge::{
            automatic_event_id, lock_active_intent_for_request, persist_auto_merge_stop,
        },
        request_lifecycle_effects::persist_closed_request,
        request_stack,
    },
    error::PostgresError,
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        CloseRequestInput, CloseRequestMutation, Request, RequestAutoMergeStopReason, RequestState,
        StoppedAutoMergeIntent, close_request, stop_request_auto_merge,
    },
};
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter};

pub(in crate::db) async fn lock_graphs(
    tx: &DatabaseTransaction,
    repo_id: &str,
    request_id: &str,
    merging: bool,
) -> Result<(), PostgresError> {
    let members = member_ids(tx, request_id).await?;
    if members.len() > 1 {
        let ids = members.iter().map(String::as_str).collect::<Vec<_>>();
        request_stack::lock_graphs(tx, repo_id, &ids).await?;
    } else if merging {
        request_stack::lock_graphs(tx, repo_id, &[request_id]).await?;
    }
    Ok(())
}

pub(in crate::db) async fn open_others(
    tx: &DatabaseTransaction,
    request: &Request,
) -> Result<Vec<Request>, PostgresError> {
    let mut ids = member_ids(tx, &request.id).await?;
    ids.retain(|id| *id != request.id);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut open = Vec::new();
    for row in Entity::find().filter(Column::Id.is_in(ids)).all(tx).await? {
        let other = row.try_into_domain()?;
        if other.repo_id != request.repo_id || other.view != request.view {
            return Err(PostgresError::conflict(
                "approaches must share a repository and view",
            ));
        }
        match other.state() {
            RequestState::Merged => {
                return Err(PostgresError::conflict(
                    "another approach has already merged",
                ));
            }
            RequestState::Open => open.push(other),
            RequestState::Asked | RequestState::Draft | RequestState::Closed => {}
        }
    }
    Ok(open)
}

pub(super) async fn opening(
    tx: &DatabaseTransaction,
    request: &Request,
    now_unix: u64,
) -> Result<Vec<StoppedAutoMergeIntent>, PostgresError> {
    let mut stopped = Vec::new();
    for other in open_others(tx, request).await? {
        if let Some(active) = lock_active_intent_for_request(tx, &other.id).await? {
            let mutation = stop_request_auto_merge(
                &other,
                &active.intent,
                RequestAutoMergeStopReason::RequestChanged,
                automatic_event_id("stopped", &active.intent.id),
                now_unix
                    .max(other.updated_at_unix)
                    .max(active.intent.updated_at_unix),
            )?;
            persist_auto_merge_stop(tx, active.model, &mutation, &mut stopped).await?;
        }
    }
    Ok(stopped)
}

pub(in crate::db) async fn close_others(
    tx: &DatabaseTransaction,
    merged: &Request,
    context: &RepositoryAccessContext,
    expected_alternative_revision_ids: &[String],
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    let open = open_others(tx, merged).await?;
    let ids = open
        .iter()
        .map(|other| other.id.clone())
        .collect::<Vec<_>>();
    let revisions = crate::db::request_revision_rows::current_revision_ids(tx, &ids).await?;
    let mut current = revisions.values().collect::<Vec<_>>();
    let mut expected = expected_alternative_revision_ids.iter().collect::<Vec<_>>();
    current.sort_unstable();
    expected.sort_unstable();
    if current.len() != open.len() || current != expected {
        return Err(PostgresError::conflict(
            "open approaches changed; refresh the request before merging",
        ));
    }
    for other in open {
        let input = CloseRequestInput {
            request_id: other.id.clone(),
            actor_user_id: merged
                .merged_by_user_id()
                .ok_or_else(|| PostgresError::internal_message("missing merge actor"))?
                .to_owned(),
            actor_is_maintainer: context.access.is_maintainer(),
            reason: None,
            event_id: generate_id(GeneratedIdKind::RequestResolvedEvent)?,
            now_unix: now_unix.max(other.updated_at_unix),
        };
        let CloseRequestMutation::Closed { request, event } =
            close_request(other, Vec::new(), Vec::new(), input)?
        else {
            return Err(PostgresError::internal_message(
                "cannot close an unsubmitted approach",
            ));
        };
        persist_closed_request(tx, &request, &event, request.updated_at_unix, stopped).await?;
    }
    Ok(())
}
