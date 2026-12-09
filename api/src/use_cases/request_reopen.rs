use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError,
    git::request_refs::{
        MISSING_REVISION_OBJECTS, create_request_receive_pack_staging_repo, head_content_readable,
        with_request_head_store_repo,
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
        request_stack_landing::prepare_github_merge_stack_landing,
    },
};
use scope_domain::{
    repository::{RepositoryIncarnation, VcsBackend, access::RepositoryAccessContext},
    requests::{
        ReopenParentPin, ReopenRequestFacts, ReopenRequestInput, Request, RequestBase,
        RequestChange, RequestState, RequestTimelineMutation, StoppedAutoMergeIntent,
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
use std::path::Path;

#[tracing::instrument(skip_all, name = "use_case.request.reopen")]
pub(crate) async fn reopen_request(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    user_id: &str,
    source: EventSource,
) -> Result<RequestTimelineMutation, ApiError> {
    ensure_request_reopen_allowed(request, user_id, repo.access.is_maintainer())?;
    let git = match (request.change.as_ref(), repo.record.vcs_backend) {
        (None, _) => HeadGitFacts {
            head_readable: true,
            ..HeadGitFacts::default()
        },
        (Some(change), VcsBackend::Native) => {
            native_head_facts(state, repo, request, change).await?
        }
        (Some(change), VcsBackend::Git) => {
            head_git_facts(state, &repo.incarnation(), request, change).await?
        }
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
        AfterCommit::request_summary(&repo.incarnation(), RepoChangeReason::RequestReopened),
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

async fn head_git_facts(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    change: &RequestChange,
) -> Result<HeadGitFacts, ApiError> {
    let mut facts = HeadGitFacts::of(change);
    let requests = state.metadata.requests();
    let Some(revision) = requests
        .latest_request_revision(&request.id)
        .await?
        .filter(|revision| revision.new_head_oid == change.head_oid)
    else {
        return Ok(facts);
    };
    let parent = match change.base.parent_request_id() {
        Some(parent_id) => requests.request_by_id(parent_id).await?,
        None => None,
    };
    let open_parent = parent
        .as_ref()
        .filter(|parent| parent.state() == RequestState::Open);
    let needs_staging = open_parent.is_some()
        || !requests
            .request_stack_children(&request.id)
            .await?
            .is_empty();
    let staging_state = state.clone();
    let staging_incarnation = incarnation.clone();
    let staging = match with_request_head_store_repo(
        state,
        incarnation,
        request,
        &revision,
        move |raw_repo, revision| {
            if !head_content_readable(raw_repo, &revision.new_head_oid)? {
                return Err(ApiError::infrastructure_unavailable(
                    MISSING_REVISION_OBJECTS,
                ));
            }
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
    .await
    {
        Err(error) if error.operator_diagnostic() == MISSING_REVISION_OBJECTS => {
            return Ok(facts);
        }
        staging => staging?,
    };
    facts.head_readable = true;
    if let Some(parent) = reopened_onto_landed_parent(request, parent.as_ref()) {
        facts.landed_parent =
            prepare_github_merge_stack_landing(state, incarnation, parent, vec![request.clone()])
                .await?
                .pop();
        facts.parent_pin = facts.landed_parent.as_ref().map(|landed| ReopenParentPin {
            parent_head_oid: landed.parent_head_oid.clone(),
            parent_contains_pin: landed.parent_contains_pin,
        });
    }
    if let Some(staging) = staging {
        let stacked = stack_git_facts(
            state,
            incarnation,
            request,
            open_parent,
            &staging,
            &mut facts,
        )
        .await;
        crate::git::storage::discard_dir(&staging);
        stacked?;
    }
    Ok(facts)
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

async fn stack_git_facts(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    open_parent: Option<&Request>,
    staging: &Path,
    facts: &mut HeadGitFacts,
) -> Result<(), ApiError> {
    if let Some(parent) = open_parent {
        let parent_head_oid = &parent.change()?.head_oid;
        let revision = state
            .metadata
            .requests()
            .latest_request_revision(&parent.id)
            .await?
            .filter(|revision| &revision.new_head_oid == parent_head_oid)
            .ok_or_else(|| ApiError::conflict("request parent has no saved current revision"))?;
        restore_request_objects(state, incarnation, parent, &revision, staging).await?;
        facts.parent_pin = Some(ReopenParentPin {
            parent_head_oid: parent_head_oid.clone(),
            parent_contains_pin: parent_contains_child_pin(
                state,
                incarnation,
                request,
                staging,
                parent_head_oid,
            )
            .await?,
        });
    }
    facts.stack_children = request_stack_child_publication_facts(
        state,
        incarnation,
        request,
        staging,
        &request.change()?.head_oid,
    )
    .await?;
    Ok(())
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
