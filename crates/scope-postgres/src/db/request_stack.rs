use super::{
    RequestStore, acquire_aggregate_lock, entities,
    request_auto_merge::{
        automatic_event_id, lock_active_intent_for_request, persist_auto_merge_stop,
    },
    request_rows::{request_by_id, save_request_row},
};
use crate::db::locks::{RepositoryLock, lock_repository};
use crate::error::PostgresError;
use scope_domain::requests::{
    REQUEST_STACK_MAX_ANCESTORS, Request, RequestBase, RequestParentGitFacts,
    StoppedAutoMergeIntent, refresh_request_stack, stop_request_auto_merge,
};
use scope_domain::views::Views;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
    TransactionTrait,
};
use std::collections::{BTreeMap, BTreeSet};

mod publication;
pub(super) use publication::{validate_publication, validate_start};

#[derive(Clone, Debug)]
pub struct RequestParentPublicationFacts {
    pub request_id: String,
    pub revision_id: String,
    pub head_oid: String,
    pub base_version: u64,
    pub parent_contains_pin: bool,
    pub child_contains_pin: bool,
    pub expected_repo_change_version: u64,
}

#[derive(Clone, Debug)]
pub enum RequestBasePublicationFacts {
    Unchanged {
        expected_repo_change_version: u64,
    },
    Main {
        main_head_oid: String,
        child_contains_main: bool,
        expected_repo_change_version: u64,
    },
    Request(RequestParentPublicationFacts),
}

pub(super) struct ValidatedRequestPublication {
    pub parent: Option<Request>,
    pub depth: u32,
}

#[derive(Clone, Debug)]
pub struct RequestStackChildFacts {
    pub parent_head_oid: String,
    pub request_id: String,
    pub head_oid: String,
    pub base_version: u64,
    pub parent_contains_pin: bool,
    pub main_contains_pin: bool,
    pub contained_main_oid: Option<String>,
    pub accepted_view_main_oid: Option<String>,
    pub contained_main_descends_from_ancestor: bool,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_view_mains"))]
    pub async fn request_view_mains(
        &self,
        repo_id: &str,
    ) -> Result<scope_domain::requests::RequestViewMains, PostgresError> {
        let Some(repository) = entities::repository::Entity::find_by_id(repo_id.to_string())
            .one(self.db.as_ref())
            .await
            .map_err(PostgresError::internal)?
        else {
            return Ok(Default::default());
        };
        let config: scope_domain::repo_config::RepoConfig =
            super::decode_json(repository.repo_config)?;
        super::projection_read_models::request_view_mains(
            self.db.as_ref(),
            repo_id,
            super::integer_columns::i64_to_u64(repository.content_version, "repository version")?,
            config.views(),
        )
        .await
    }

    pub async fn request_stack_children(
        &self,
        parent_id: &str,
    ) -> Result<Vec<Request>, PostgresError> {
        children(self.db.as_ref(), parent_id).await
    }

    pub async fn mark_request_integration_conflict(
        &self,
        request_id: &str,
        actor_user_id: &str,
        expected_head_oid: &str,
        expected_base_version: u64,
        expected_main_oid: &str,
        now_unix: u64,
    ) -> Result<(Request, Vec<StoppedAutoMergeIntent>), PostgresError> {
        let tx = self.db.begin().await.map_err(PostgresError::internal)?;
        let observed = request_by_id(&tx, request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        lock_repository(&tx, &observed.repo_id, RepositoryLock::MainWrite).await?;
        lock_graph(&tx, &observed, None).await?;
        let (repo, request) =
            super::request_access::lock_request_repository(&tx, request_id, actor_user_id).await?;
        if !super::request_access::request_policy_for_user(&tx, &repo, &request, actor_user_id)
            .await?
            .branch_mutable
        {
            return Err(PostgresError::permission_denied(
                "request branch edit permission required",
            ));
        }
        let main = entities::git_head::Entity::find_by_id(&request.repo_id)
            .one(&tx)
            .await
            .map_err(PostgresError::internal)?
            .ok_or_else(|| PostgresError::conflict("repository has no accepted main"))?;
        if main.head_oid != expected_main_oid {
            return Err(PostgresError::conflict(
                "main changed while computing request integration",
            ));
        }
        let mutation = scope_domain::requests::mark_request_integration_conflict(
            request,
            expected_head_oid,
            expected_base_version,
            now_unix,
        )?;
        let mut stopped = Vec::new();
        let request = persist_refresh(&tx, mutation, now_unix, &mut stopped).await?;
        refresh_descendants(&tx, &request, now_unix, &mut stopped).await?;
        tx.commit().await.map_err(PostgresError::internal)?;
        Ok((request, stopped))
    }
}

pub(super) async fn children<C: ConnectionTrait>(
    conn: &C,
    parent_id: &str,
) -> Result<Vec<Request>, PostgresError> {
    entities::request::Entity::find()
        .filter(entities::request::Column::ParentRequestId.eq(parent_id))
        .filter(entities::request::Column::ClosedAtUnix.is_null())
        .filter(entities::request::Column::MergedAtUnix.is_null())
        .order_by_asc(entities::request::Column::Id)
        .all(conn)
        .await
        .map_err(PostgresError::internal)?
        .into_iter()
        .map(entities::request::Model::try_into_domain)
        .collect()
}

pub(super) async fn ancestry<C: ConnectionTrait>(
    conn: &C,
    base: &RequestBase,
) -> Result<Vec<Request>, PostgresError> {
    let mut next = match base {
        RequestBase::Main { .. } => None,
        RequestBase::Request { request_id, .. } => Some(request_id.clone()),
    };
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(id) = next {
        if !seen.insert(id.clone()) || result.len() >= REQUEST_STACK_MAX_ANCESTORS as usize {
            return Err(PostgresError::conflict(
                "request stack is cyclic or exceeds 32 ancestors",
            ));
        }
        let request = request_by_id(conn, &id)
            .await?
            .ok_or_else(|| PostgresError::conflict("request parent is unavailable"))?;
        next = match &request.change()?.base {
            RequestBase::Main { .. } => None,
            RequestBase::Request { request_id, .. } => Some(request_id.clone()),
        };
        result.push(request);
    }
    Ok(result)
}

pub(super) async fn refresh_children(
    tx: &DatabaseTransaction,
    parent: &Request,
    facts: &[RequestStackChildFacts],
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    let direct = children(tx, &parent.id).await?;
    let by_id = facts
        .iter()
        .map(|fact| (fact.request_id.as_str(), fact))
        .collect::<BTreeMap<_, _>>();
    if by_id.len() != facts.len() || by_id.len() != direct.len() {
        return Err(PostgresError::conflict(
            "request children changed during preparation",
        ));
    }
    let mut pending = Vec::new();
    for child in direct {
        let fact = by_id.get(child.id.as_str()).ok_or_else(|| {
            PostgresError::conflict("request children changed during preparation")
        })?;
        if fact.parent_head_oid != parent.change()?.head_oid
            || fact.head_oid != child.change()?.head_oid
            || fact.base_version != child.change()?.base_version
        {
            return Err(PostgresError::conflict(
                "request child changed during preparation",
            ));
        }
        pending.push((child, parent.clone(), fact.parent_contains_pin));
    }
    let mut seen = BTreeSet::new();
    while let Some((child, parent, contains_pin)) = pending.pop() {
        if !seen.insert(child.id.clone()) {
            return Err(PostgresError::conflict("request stack contains a cycle"));
        }
        acquire_aggregate_lock(tx, "request", &child.id).await?;
        let mutation = refresh_request_stack(
            child.clone(),
            Some(&parent),
            RequestParentGitFacts {
                parent_contains_pin: contains_pin,
                ancestor_blocked: parent.change()?.stack_status.requires_restack(),
                integration_conflict: child.change()?.stack_status
                    == scope_domain::requests::RequestStackStatus::IntegrationConflict,
            },
            now_unix,
        )?;
        let updated = persist_refresh(tx, mutation, now_unix, stopped).await?;
        for descendant in children(tx, &updated.id).await? {
            let contains = descendant.change()?.stack_status
                != scope_domain::requests::RequestStackStatus::ParentRewritten;
            pending.push((descendant, updated.clone(), contains));
        }
    }
    Ok(())
}

async fn persist_refresh(
    tx: &DatabaseTransaction,
    mutation: scope_domain::requests::RequestStackRefreshMutation,
    now_unix: u64,
    stopped_auto_merges: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<Request, PostgresError> {
    let mut request = mutation.request;
    if let Some(stop_reason) = mutation.effects.stop_auto_merge
        && let Some(stored) = lock_active_intent_for_request(tx, &request.id).await?
    {
        let stopped = stop_request_auto_merge(
            &request,
            &stored.intent,
            stop_reason,
            automatic_event_id("stopped", &stored.intent.id),
            now_unix.max(request.updated_at_unix),
        )?;
        persist_auto_merge_stop(tx, stored.model, &stopped, stopped_auto_merges).await?;
        request = stopped.request;
    } else {
        save_request_row(tx, &request).await?;
    }
    if mutation.effects.reactivate_attention {
        super::request_attention::reactivate_attention_for_stack_blocker(
            tx,
            &request.id,
            request.activity_version,
            now_unix,
        )
        .await?;
    }
    Ok(request)
}

pub(super) async fn close_children(
    tx: &DatabaseTransaction,
    parent: &Request,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    let facts = children(tx, &parent.id)
        .await?
        .into_iter()
        .map(|child| descendant_facts(parent, child, true))
        .collect::<Result<Vec<_>, PostgresError>>()?;
    refresh_children(tx, parent, &facts, now_unix, stopped).await
}

async fn refresh_descendants(
    tx: &DatabaseTransaction,
    parent: &Request,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    let facts = children(tx, &parent.id)
        .await?
        .into_iter()
        .map(|child| {
            let parent_contains_pin = child.change()?.stack_status
                != scope_domain::requests::RequestStackStatus::ParentRewritten;
            descendant_facts(parent, child, parent_contains_pin)
        })
        .collect::<Result<Vec<_>, PostgresError>>()?;
    refresh_children(tx, parent, &facts, now_unix, stopped).await
}

fn descendant_facts(
    parent: &Request,
    child: Request,
    parent_contains_pin: bool,
) -> Result<RequestStackChildFacts, PostgresError> {
    let change = child.change()?;
    Ok(RequestStackChildFacts {
        parent_head_oid: parent.change()?.head_oid.clone(),
        head_oid: change.head_oid.clone(),
        base_version: change.base_version,
        request_id: child.id,
        parent_contains_pin,
        main_contains_pin: false,
        contained_main_oid: None,
        accepted_view_main_oid: None,
        contained_main_descends_from_ancestor: false,
    })
}

const GRAPH_LOCK_ATTEMPTS: usize = 8;

pub(super) async fn lock_graph(
    tx: &DatabaseTransaction,
    request: &Request,
    selected_base: Option<&RequestBase>,
) -> Result<Request, PostgresError> {
    let mut observed = request.clone();
    for _ in 0..GRAPH_LOCK_ATTEMPTS {
        let ids = graph_ids(tx, &observed, selected_base).await?;
        let attempt = tx.begin().await?;
        for id in &ids {
            acquire_aggregate_lock(&attempt, "request", id).await?;
        }
        let locked = request_by_id(&attempt, &request.id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        if graph_ids(&attempt, &locked, selected_base).await? == ids {
            attempt.commit().await?;
            return Ok(locked);
        }
        attempt.rollback().await?;
        observed = locked;
    }
    Err(PostgresError::conflict(
        "request stack kept changing while it was locked; retry",
    ))
}

pub(super) async fn lock_graphs(
    tx: &DatabaseTransaction,
    repo_id: &str,
    request_ids: &[&str],
) -> Result<(), PostgresError> {
    let mut ids = landing_graph_ids(tx, repo_id, request_ids).await?;
    for _ in 0..GRAPH_LOCK_ATTEMPTS {
        let attempt = tx.begin().await?;
        for id in &ids {
            acquire_aggregate_lock(&attempt, "request", id).await?;
        }
        let locked = landing_graph_ids(&attempt, repo_id, request_ids).await?;
        if locked == ids {
            super::github::pull_requests::lock_carriers_for_batch(&attempt, repo_id, &ids).await?;
            attempt.commit().await?;
            return Ok(());
        }
        attempt.rollback().await?;
        ids = locked;
    }
    Err(PostgresError::conflict(
        "request stacks kept changing while they were locked; retry",
    ))
}

async fn landing_graph_ids<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    request_ids: &[&str],
) -> Result<BTreeSet<String>, PostgresError> {
    let mut ids = BTreeSet::new();
    for request_id in request_ids {
        let Some(request) = request_by_id(conn, request_id)
            .await?
            .filter(|request| request.repo_id == repo_id)
        else {
            continue;
        };
        if let Ok(graph) = graph_ids(conn, &request, None).await {
            ids.extend(graph);
        }
        ids.extend(
            super::request_links::resolves(conn, request_id)
                .await?
                .into_iter()
                .map(|link| link.resolved_request_id),
        );
    }
    Ok(ids)
}

async fn graph_ids<C: ConnectionTrait>(
    conn: &C,
    request: &Request,
    selected_base: Option<&RequestBase>,
) -> Result<BTreeSet<String>, PostgresError> {
    let mut ids = match &request.change {
        Some(change) => ancestry(conn, &change.base)
            .await?
            .into_iter()
            .map(|parent| parent.id)
            .collect::<BTreeSet<_>>(),
        None => BTreeSet::new(),
    };
    let mut pending = vec![request.id.clone()];
    while let Some(id) = pending.pop() {
        if !ids.insert(id.clone()) {
            return Err(PostgresError::conflict("request stack contains a cycle"));
        }
        pending.extend(children(conn, &id).await?.into_iter().map(|child| child.id));
    }
    if let Some(selected_base) = selected_base {
        for ancestor in ancestry(conn, selected_base).await? {
            if ancestor.repo_id != request.repo_id || ancestor.view != request.view {
                return Err(PostgresError::conflict(
                    "request parent must share the repository and view",
                ));
            }
            ids.insert(ancestor.id);
        }
    }
    Ok(ids)
}

pub(super) async fn retarget_children(
    tx: &DatabaseTransaction,
    parent: &Request,
    facts: &[RequestStackChildFacts],
    views: &Views,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<(), PostgresError> {
    let direct = children(tx, &parent.id).await?;
    let by_id = facts
        .iter()
        .map(|fact| (fact.request_id.as_str(), fact))
        .collect::<BTreeMap<_, _>>();
    if by_id.len() != facts.len() || by_id.len() != direct.len() {
        return Err(PostgresError::conflict(
            "request children changed during preparation",
        ));
    }
    for child in direct {
        let fact = by_id.get(child.id.as_str()).ok_or_else(|| {
            PostgresError::conflict("request children changed during preparation")
        })?;
        retarget_child(tx, parent, child, fact, views, now_unix, stopped).await?;
    }
    let remaining = children(tx, &parent.id).await?;
    let remaining_facts = remaining
        .iter()
        .filter_map(|child| by_id.get(child.id.as_str()).map(|fact| (*fact).clone()))
        .collect::<Vec<_>>();
    refresh_children(tx, parent, &remaining_facts, now_unix, stopped).await
}

pub(super) async fn retarget_child(
    tx: &DatabaseTransaction,
    parent: &Request,
    child: Request,
    fact: &RequestStackChildFacts,
    views: &Views,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<Request, PostgresError> {
    if fact.head_oid != child.change()?.head_oid
        || fact.base_version != child.change()?.base_version
    {
        return Err(PostgresError::conflict(
            "request child changed during preparation",
        ));
    }
    if parent.merged_head_oid() != Some(fact.parent_head_oid.as_str()) {
        return Err(PostgresError::conflict(
            "landed parent ancestry changed during preparation",
        ));
    }
    if !fact.parent_contains_pin {
        return Ok(child);
    }
    if !views.is_full(&child.view) {
        let repo = super::request_access::repo_by_id(
            tx,
            &child.repo_id,
            parent
                .merged_by_user_id()
                .ok_or_else(|| PostgresError::conflict("parent merger is missing"))?,
        )
        .await?;
        let actual = publication::accepted_main_oid(tx, &repo, &child.view).await?;
        if fact.accepted_view_main_oid.as_ref() != Some(&actual) {
            return Err(PostgresError::conflict(
                "request view main changed during parent landing",
            ));
        }
    }
    let mutation = scope_domain::requests::retarget_request_after_parent_merge(
        child,
        parent,
        scope_domain::requests::RetargetRequestAfterParentMergeInput {
            parent_head_oid: fact.parent_head_oid.clone(),
            event_id: super::generated_ids::generate_id(
                super::GeneratedIdKind::RequestMergedEvent,
            )?,
            now_unix,
            parent_contains_pin: fact.parent_contains_pin,
            main_contains_pin: fact.main_contains_pin,
            contained_main_oid: fact.contained_main_oid.clone(),
            accepted_view_main_oid: fact.accepted_view_main_oid.clone(),
            contained_main_descends_from_ancestor: fact.contained_main_descends_from_ancestor,
        },
        views,
    )?;
    let request = if mutation.effects.preserve_auto_merge_intent {
        save_request_row(tx, &mutation.request).await?;
        mutation.request
    } else {
        persist_refresh(
            tx,
            scope_domain::requests::RequestStackRefreshMutation {
                effects: scope_domain::requests::RequestStackRefreshEffects {
                    stop_auto_merge: mutation
                        .request
                        .change()?
                        .stack_status
                        .auto_merge_stop_reason(),
                    reactivate_attention: true,
                },
                request: mutation.request,
            },
            now_unix,
            stopped,
        )
        .await?
    };
    super::request_rows::insert_request_event_row(tx, &mutation.event).await?;
    if mutation.effects.rebind_check_context {
        tx.execute_raw(sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres,
            "UPDATE scope_request_check_evaluations SET base_version = $2 WHERE id = (SELECT current_check_evaluation_id FROM scope_requests WHERE id = $1)",
            [request.id.clone().into(), super::integer_columns::u64_to_i64(request.change()?.base_version, "request base version")?.into()])).await.map_err(PostgresError::internal)?;
    }
    tx.execute_raw(sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres,
        "UPDATE scope_request_auto_merge_intents SET next_attempt_at_unix = $2 WHERE request_id = $1 AND status = 'Active'",
        [request.id.clone().into(), super::integer_columns::u64_to_i64(now_unix, "auto-merge wake time")?.into()])).await.map_err(PostgresError::internal)?;
    refresh_descendants(tx, &request, now_unix, stopped).await?;
    Ok(request)
}

#[cfg(test)]
mod tests;
