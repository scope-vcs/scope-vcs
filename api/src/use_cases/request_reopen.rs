use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError, persistence::generate_prefixed_id, persistence::unix_now,
    repo_events::RepoChangeReason, state::AppState,
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        ReopenParentPin, ReopenRequestFacts, ReopenRequestInput, Request, RequestBase,
        RequestChange, RequestTimelineMutation, StoppedAutoMergeIntent,
        ensure_request_reopen_allowed, reopen_request as reopen, reopened_onto_landed_parent,
        request_actor_role,
    },
};
use scope_postgres::{
    db::{RequestStackChildFacts, RequestStore},
    error::PostgresError,
};
use scope_product_analytics::{EventSource, ProductEvent};
use scope_vcs::native_empty_main_oid;

#[tracing::instrument(skip_all, name = "use_case.request.reopen")]
pub(crate) async fn reopen_request(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    user_id: &str,
    source: EventSource,
) -> Result<RequestTimelineMutation, ApiError> {
    ensure_request_reopen_allowed(request, user_id, repo.access.is_maintainer())?;
    let git = match request.change.as_ref() {
        None => HeadGitFacts {
            head_readable: true,
            ..HeadGitFacts::default()
        },
        Some(change) => native_head_facts(state, repo, request, change).await?,
    };
    let (mutation, stopped_auto_merges) = persist_reopen(
        &state.metadata.requests(),
        ReopenRequestInput {
            request_id: request.id.clone(),
            actor_user_id: user_id.to_string(),
            event_id: generate_prefixed_id("event_request_reopened_")?,
            now_unix: unix_now()?,
        },
        git,
    )
    .await?;
    state.after_commit([
        AfterCommit::Analytics(
            ProductEvent::request_reopened(
                user_id,
                repo.incarnation().incarnation_id(),
                &request.id,
                request.view.clone(),
                request_actor_role(repo.access.clone()),
            )
            .with_source(source),
        ),
        AfterCommit::request_change(
            &repo.incarnation(),
            &request.view,
            RepoChangeReason::RequestReopened,
        ),
    ]);
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(state, stopped_auto_merges);
    crate::use_cases::request_checks::best_effort_evaluate_saved_head(
        state,
        &repo.record,
        &mutation.request,
    )
    .await;
    Ok(mutation)
}

#[derive(Default)]
struct HeadGitFacts {
    head_oid: Option<String>,
    base_version: Option<u64>,
    head_readable: bool,
    parent_pin: Option<ReopenParentPin>,
    landed_parent: Option<RequestStackChildFacts>,
    stack_children: Vec<RequestStackChildFacts>,
}

impl HeadGitFacts {
    fn of(change: &RequestChange) -> Self {
        Self {
            head_oid: Some(change.head_oid.clone()),
            base_version: Some(change.base_version),
            head_readable: change.pushed_at_unix.is_none(),
            ..Self::default()
        }
    }
}

async fn native_head_facts(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    change: &RequestChange,
) -> Result<HeadGitFacts, ApiError> {
    let mut facts = HeadGitFacts::of(change);
    let policy = crate::vcs::current_policy(state, repo).await?;
    let store = state.metadata.native_vcs();
    let Some(revision) = store.latest_request_revision(&request.id).await? else {
        return Ok(facts);
    };
    let authorized = (&policy.repo_config, &request.view);
    facts.head_readable = store
        .request_revision_stored(&repo.record.id, authorized, &revision)
        .await?;
    if !facts.head_readable {
        return Ok(facts);
    }
    let parent = match change.base.parent_request_id() {
        Some(parent_id) => state.metadata.requests().request_by_id(parent_id).await?,
        None => None,
    };
    if let (Some(parent), RequestBase::Request { revision_id, .. }) =
        (parent.as_ref(), &change.base)
    {
        let parent_head_oid = parent.change()?.head_oid.clone();
        let parent_contains_pin = store
            .request_lineage_contains(&parent.id, revision_id)
            .await?;
        let latest = store.latest_request_revision(&parent.id).await?;
        let exact = latest.is_some_and(|latest| latest.revision_id == *revision_id);
        if reopened_onto_landed_parent(request, Some(parent)).is_some() {
            let zones = repo.views.view_zones(&request.view);
            let view_main = store
                .main_oid(&repo.record.id, &zones.into_iter().collect::<Vec<_>>())
                .await?
                .unwrap_or_else(|| native_empty_main_oid(&repo.record.incarnation_id));
            facts.landed_parent = Some(RequestStackChildFacts {
                parent_head_oid: parent_head_oid.clone(),
                request_id: request.id.clone(),
                head_oid: change.head_oid.clone(),
                base_version: change.base_version,
                parent_contains_pin,
                main_contains_pin: parent_contains_pin,
                contained_main_oid: exact.then(|| view_main.clone()),
                accepted_view_main_oid: Some(view_main),
                contained_main_descends_from_ancestor: parent_contains_pin && exact,
            });
        }
        facts.parent_pin = Some(ReopenParentPin {
            parent_head_oid,
            parent_contains_pin,
        });
    }
    facts.stack_children = crate::vcs::stack_child_facts(state, request, &change.head_oid).await?;
    Ok(facts)
}

async fn persist_reopen(
    store: &RequestStore,
    input: ReopenRequestInput,
    git: HeadGitFacts,
) -> Result<(RequestTimelineMutation, Vec<StoppedAutoMergeIntent>), PostgresError> {
    let tx = store
        .begin_request_with_stack(&input.request_id, &input.actor_user_id)
        .await?;
    let facts = ReopenRequestFacts {
        event_id_exists: tx.event_id_exists(&input.event_id).await?,
        public_working_request_count: tx.public_working_request_count().await?,
        public_open_ask_count: tx.public_open_ask_count().await?,
        expected_head_oid: git.head_oid,
        expected_base_version: git.base_version,
        head_readable: git.head_readable,
        parent_pin: git.parent_pin,
    };
    let parent = tx.stack_parent().await?;
    let now_unix = input.now_unix;
    let RequestTimelineMutation { request, event } = reopen(
        tx.request().clone(),
        tx.actor(),
        parent.as_ref(),
        facts,
        input,
    )?;
    let (request, stopped_auto_merges) = tx
        .save_reopen(
            request,
            &event,
            parent.as_ref(),
            git.landed_parent.as_ref(),
            &git.stack_children,
            now_unix,
        )
        .await?;
    tx.commit().await?;
    Ok((
        RequestTimelineMutation { request, event },
        stopped_auto_merges,
    ))
}

#[cfg(test)]
mod tests;
