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
};
use scope_domain::{
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{
        ReopenRequestFacts, ReopenRequestInput, Request, RequestTimelineMutation,
        ensure_request_reopen_allowed, reopen_request as reopen, request_actor_role,
    },
};
use scope_postgres::{
    db::{RequestStackChildFacts, RequestStore},
    error::PostgresError,
};
use scope_product_analytics::ProductEvent;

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
            head_readable: git.head_readable,
            stack_children: git.stack_children,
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
    stack_children: Vec<RequestStackChildFacts>,
}

impl HeadGitFacts {
    fn childless(head_readable: bool) -> Self {
        Self {
            head_readable,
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
        return Ok(HeadGitFacts::childless(request.pushed_at_unix.is_none()));
    };
    let has_children = !requests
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
            has_children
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
            return Ok(HeadGitFacts::childless(false));
        }
        Err(error) => return Err(error),
    };
    let Some(staging) = staging else {
        return Ok(HeadGitFacts::childless(true));
    };
    let stack_children =
        crate::use_cases::request_base_publication::request_stack_child_publication_facts(
            state,
            incarnation,
            request,
            &staging,
            &request.head_oid,
        )
        .await;
    crate::git::storage::discard_dir(&staging);
    Ok(HeadGitFacts {
        head_readable: true,
        stack_children: stack_children?,
    })
}

pub(crate) struct ReopenRequestCommand {
    pub(crate) request_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) head_readable: bool,
    pub(crate) stack_children: Vec<RequestStackChildFacts>,
    pub(crate) event_id: String,
    pub(crate) now_unix: u64,
}

pub(crate) async fn persist_reopen(
    store: &RequestStore,
    command: ReopenRequestCommand,
) -> Result<RequestTimelineMutation, PostgresError> {
    let tx = store
        .begin_request_with_stack(&command.request_id, &command.actor_user_id)
        .await?;
    let facts = ReopenRequestFacts {
        event_id_exists: tx.event_id_exists(&command.event_id).await?,
        public_working_request_count: tx.public_working_request_count().await?,
        head_readable: command.head_readable,
    };
    let mutation = reopen(
        tx.request().clone(),
        facts,
        ReopenRequestInput {
            request_id: command.request_id,
            actor_user_id: command.actor_user_id,
            actor_is_maintainer: tx.repository().access.is_maintainer(),
            event_id: command.event_id,
            now_unix: command.now_unix,
        },
    )?;
    tx.save_reopen(&mutation, &command.stack_children, command.now_unix)
        .await?;
    tx.commit().await?;
    Ok(mutation)
}

#[cfg(test)]
mod tests;
