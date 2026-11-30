use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError,
    git::request_refs::{
        MISSING_REVISION_OBJECTS, create_request_receive_pack_staging_repo,
        with_request_revision_store_repo,
    },
    persistence::unix_now,
    persistence_ids::generate_prefixed_id,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{
        request_base_publication::{
            parent_contains_child_pin, request_stack_child_publication_facts,
            restore_request_objects,
        },
        request_stack_landing::landed_parent_stack_facts,
    },
};
use scope_domain::{
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{
        ReopenParentPin, ReopenRequestFacts, ReopenRequestInput, Request, RequestState,
        RequestTimelineMutation, ensure_request_reopen_allowed, reopen_request as reopen,
        reopened_onto_landed_parent, request_actor_role,
    },
};
use scope_postgres::{
    db::{RequestStackChildFacts, RequestStore},
    error::PostgresError,
};
use scope_product_analytics::ProductEvent;
use std::path::Path;

#[tracing::instrument(skip_all, name = "use_case.request.reopen")]
pub(crate) async fn reopen_request(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    user_id: &str,
) -> Result<RequestTimelineMutation, ApiError> {
    ensure_request_reopen_allowed(request, user_id, repo.access.is_maintainer())?;
    let git = head_git_facts(state, &repo.incarnation(), request).await?;
    let mutation = persist_reopen(
        &state.metadata.requests(),
        ReopenRequestCommand {
            request_id: request.id.clone(),
            actor_user_id: user_id.to_string(),
            expected_head_oid: request.head_oid.clone(),
            expected_base_version: request.base_version,
            git,
            event_id: generate_prefixed_id("event_request_reopened_")?,
            now_unix: unix_now()?,
        },
    )
    .await?;
    state.after_commit([
        AfterCommit::Analytics(ProductEvent::request_reopened(
            user_id,
            repo.incarnation().incarnation_id(),
            &request.id,
            request.view.clone(),
            request_actor_role(repo.access.clone()),
        )),
        AfterCommit::request_summary(&repo.incarnation(), RepoChangeReason::RequestReopened),
    ]);
    crate::use_cases::request_checks::best_effort_evaluate_saved_head(
        state,
        &repo.record,
        &mutation.request,
    )
    .await;
    Ok(mutation)
}

struct HeadGitFacts {
    head_readable: bool,
    parent_pin: Option<ReopenParentPin>,
    landed_parent_children: Vec<RequestStackChildFacts>,
    stack_children: Vec<RequestStackChildFacts>,
}

impl HeadGitFacts {
    fn unstacked(head_readable: bool) -> Self {
        Self {
            head_readable,
            parent_pin: None,
            landed_parent_children: Vec::new(),
            stack_children: Vec::new(),
        }
    }
}

async fn head_git_facts(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
) -> Result<HeadGitFacts, ApiError> {
    let requests = state.metadata.requests();
    let Some(revision) = requests
        .latest_request_revision(&request.id)
        .await?
        .filter(|revision| revision.new_head_oid == request.head_oid)
    else {
        return Ok(HeadGitFacts::unstacked(request.pushed_at_unix.is_none()));
    };
    let parent = match request.base.parent_request_id() {
        Some(parent_id) => requests
            .request_by_id(parent_id)
            .await?
            .filter(|parent| parent.state() != RequestState::Closed),
        None => None,
    };
    let needs_staging = parent.is_some()
        || !requests
            .request_stack_children(&request.id)
            .await?
            .is_empty();
    let staging_state = state.clone();
    let staging_incarnation = incarnation.clone();
    let staging = with_request_revision_store_repo(
        state,
        incarnation,
        request,
        &revision,
        move |raw_repo, _| {
            needs_staging
                .then(|| {
                    create_request_receive_pack_staging_repo(
                        &staging_state,
                        &staging_incarnation,
                        raw_repo,
                    )
                })
                .transpose()
        },
    )
    .await;
    let staging = match staging {
        Ok(staging) => staging,
        Err(error) if error.operator_diagnostic() == MISSING_REVISION_OBJECTS => {
            return Ok(HeadGitFacts::unstacked(false));
        }
        Err(error) => return Err(error),
    };
    let Some(staging) = staging else {
        return Ok(HeadGitFacts::unstacked(true));
    };
    let facts = stack_git_facts(state, incarnation, request, parent.as_ref(), &staging).await;
    crate::git::storage::discard_dir(&staging);
    facts
}

async fn stack_git_facts(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    parent: Option<&Request>,
    staging: &Path,
) -> Result<HeadGitFacts, ApiError> {
    let landed_parent_children = match reopened_onto_landed_parent(request, parent) {
        Some(parent) => {
            let mut children = state
                .metadata
                .requests()
                .request_stack_children(&parent.id)
                .await?;
            children.push(request.clone());
            landed_parent_stack_facts(state, incarnation, parent, children).await?
        }
        None => Vec::new(),
    };
    let parent_pin = match parent.filter(|parent| parent.state() == RequestState::Open) {
        Some(parent) => {
            let revision = state
                .metadata
                .requests()
                .latest_request_revision(&parent.id)
                .await?
                .filter(|revision| revision.new_head_oid == parent.head_oid)
                .ok_or_else(|| {
                    ApiError::conflict("request parent has no saved current revision")
                })?;
            restore_request_objects(state, incarnation, parent, &revision, staging).await?;
            Some(ReopenParentPin {
                parent_head_oid: parent.head_oid.clone(),
                parent_contains_pin: parent_contains_child_pin(
                    state,
                    incarnation,
                    request,
                    staging,
                    &parent.head_oid,
                )
                .await?,
            })
        }
        None => None,
    };
    Ok(HeadGitFacts {
        head_readable: true,
        parent_pin,
        landed_parent_children,
        stack_children: request_stack_child_publication_facts(
            state,
            incarnation,
            request,
            staging,
            &request.head_oid,
        )
        .await?,
    })
}

struct ReopenRequestCommand {
    request_id: String,
    actor_user_id: String,
    expected_head_oid: String,
    expected_base_version: u64,
    git: HeadGitFacts,
    event_id: String,
    now_unix: u64,
}

async fn persist_reopen(
    store: &RequestStore,
    command: ReopenRequestCommand,
) -> Result<RequestTimelineMutation, PostgresError> {
    let tx = store
        .begin_request_with_stack(&command.request_id, &command.actor_user_id)
        .await?;
    if !tx
        .actor()
        .policy(tx.request(), &command.actor_user_id)
        .exact_visible
    {
        return Err(PostgresError::not_found("request not found"));
    }
    let facts = ReopenRequestFacts {
        event_id_exists: tx.event_id_exists(&command.event_id).await?,
        public_working_request_count: tx.public_working_request_count().await?,
        expected_head_oid: command.expected_head_oid,
        expected_base_version: command.expected_base_version,
        head_readable: command.git.head_readable,
        parent_pin: command.git.parent_pin,
    };
    let parent = tx.stack_parent().await?;
    let mut mutation = reopen(
        tx.request().clone(),
        parent.as_ref(),
        facts,
        ReopenRequestInput {
            request_id: command.request_id,
            actor_user_id: command.actor_user_id,
            actor_is_maintainer: tx.repository().access.is_maintainer(),
            event_id: command.event_id,
            now_unix: command.now_unix,
        },
    )?;
    mutation.request = tx
        .save_reopen(
            &mutation,
            parent.as_ref(),
            &command.git.landed_parent_children,
            &command.git.stack_children,
            command.now_unix,
        )
        .await?;
    tx.commit().await?;
    Ok(mutation)
}

#[cfg(test)]
mod tests;
