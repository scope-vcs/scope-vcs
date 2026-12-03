use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError,
    persistence::unix_now,
    repo_access::find_read_access,
    state::AppState,
    use_cases::request_anchor_projection::{self, AnchorProjections},
};
pub(crate) use commands::{
    CreateRequestDiscussionReplyCommand, DiscussionTransition,
    ReopenAndReplyToRequestDiscussionCommand, TransitionRequestDiscussionCommand,
    persist_discussion, persist_discussion_read, persist_discussion_transition,
    persist_reopen_and_reply, persist_reply,
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        CreateRequestDiscussionInput, CreateRequestDiscussionReplyMutation,
        LINE_COMMENTS_NEED_SUBMISSION, MarkRequestDiscussionReadInput, Request,
        RequestDiscussionAnchor, RequestViewer, request_actor_role, request_policy,
    },
};
use scope_postgres::db::{
    RequestDiscussionActors, RequestDiscussionReadModel, RequestDiscussionReplyReadModel,
};
use scope_product_analytics::{EventSource, ProductEvent};

mod anchor;
mod commands;
#[cfg(test)]
mod tests;

pub(crate) struct DiscussionAnchorInput {
    pub(crate) revision_id: String,
    pub(crate) commit_oid: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) lines: Option<scope_api_contract::RequestDiscussionLineRange>,
}

pub(crate) struct CreateDiscussionCommand {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) request_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) client_discussion_id: String,
    pub(crate) body_markdown: String,
    pub(crate) anchor: Option<DiscussionAnchorInput>,
    pub(crate) source: EventSource,
}

pub(crate) struct CreateReplyCommand {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) request_id: String,
    pub(crate) discussion_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) client_reply_id: String,
    pub(crate) body_markdown: String,
    pub(crate) reply_to_reply_id: Option<String>,
    pub(crate) wait_after_reply: bool,
    pub(crate) source: EventSource,
}

pub(crate) struct TransitionDiscussionCommand {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) request_id: String,
    pub(crate) discussion_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) transition: DiscussionTransition,
    pub(crate) source: EventSource,
}

pub(crate) struct MarkDiscussionReadCommand {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) request_id: String,
    pub(crate) discussion_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) through_position: u64,
}

pub(crate) struct DiscussionMutationResult {
    pub(crate) discussion: RequestDiscussionReadModel,
    pub(crate) actors: RequestDiscussionActors,
    pub(crate) anchor_projections: AnchorProjections,
}

pub(crate) struct ReplyMutationResult {
    pub(crate) discussion: DiscussionMutationResult,
    pub(crate) reply: RequestDiscussionReplyReadModel,
    pub(crate) reply_actors: RequestDiscussionActors,
}

pub(crate) struct MarkDiscussionReadResult {
    pub(crate) read_through_position: u64,
}

pub(super) struct MutationContext {
    pub(super) repo: RepositoryAccessContext,
    pub(super) request: Request,
    can_comment_on_change: bool,
}

pub(crate) async fn create_discussion(
    state: &AppState,
    command: CreateDiscussionCommand,
) -> Result<DiscussionMutationResult, ApiError> {
    let context = mutation_context(
        state,
        &command.owner,
        &command.repo_name,
        &command.request_id,
        &command.actor_user_id,
    )
    .await?;
    let anchor = match command.anchor {
        Some(_) if !context.can_comment_on_change => {
            return Err(ApiError::forbidden(LINE_COMMENTS_NEED_SUBMISSION));
        }
        Some(anchor) => Some(anchor::validate(state, &context, anchor).await?),
        None => None,
    };
    let mutation = crate::use_cases::request_discussion_mutation::persist_discussion(
        &state.metadata.requests(),
        CreateRequestDiscussionInput {
            request_id: context.request.id.clone(),
            id: crate::persistence_ids::generate_prefixed_id("discussion")?,
            actor_user_id: command.actor_user_id.clone(),
            client_discussion_id: command.client_discussion_id,
            body_markdown: command.body_markdown,
            anchor,
            now_unix: unix_now()?,
        },
    )
    .await?;
    if mutation.created {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_created(
                &command.actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &mutation.discussion.id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
                mutation.discussion.anchor.is_some(),
            )
            .with_source(command.source),
        )]);
    }
    let discussion_id = mutation.discussion.id.clone();
    let through_position = mutation.discussion.last_activity_position;
    publish_timeline_change(state, &context, discussion_id.clone(), through_position);
    load_discussion_result(state, &context, &discussion_id, &command.actor_user_id).await
}

pub(crate) async fn create_reply(
    state: &AppState,
    command: CreateReplyCommand,
) -> Result<ReplyMutationResult, ApiError> {
    let context = mutation_context(
        state,
        &command.owner,
        &command.repo_name,
        &command.request_id,
        &command.actor_user_id,
    )
    .await?;
    let mutation = crate::use_cases::request_discussion_mutation::persist_reply(
        &state.metadata.requests(),
        CreateRequestDiscussionReplyCommand {
            request_id: context.request.id.clone(),
            discussion_id: command.discussion_id,
            id: crate::persistence_ids::generate_prefixed_id("discussion_reply")?,
            actor_user_id: command.actor_user_id.clone(),
            client_reply_id: command.client_reply_id,
            body_markdown: command.body_markdown,
            reply_to_reply_id: command.reply_to_reply_id,
            wait_after_reply: command.wait_after_reply,
            now_unix: unix_now()?,
        },
    )
    .await?;
    reply_mutation_result(
        state,
        &context,
        &command.actor_user_id,
        command.source,
        mutation,
    )
    .await
}

pub(crate) async fn transition_discussion(
    state: &AppState,
    command: TransitionDiscussionCommand,
) -> Result<DiscussionMutationResult, ApiError> {
    let context = mutation_context(
        state,
        &command.owner,
        &command.repo_name,
        &command.request_id,
        &command.actor_user_id,
    )
    .await?;
    let event_prefix = match command.transition {
        DiscussionTransition::Resolve => "event_request_discussion_resolved",
        DiscussionTransition::Reopen => "event_request_discussion_reopened",
    };
    let discussion = crate::use_cases::request_discussion_mutation::persist_discussion_transition(
        &state.metadata.requests(),
        TransitionRequestDiscussionCommand {
            request_id: context.request.id.clone(),
            discussion_id: command.discussion_id.clone(),
            actor_user_id: command.actor_user_id.clone(),
            event_id: crate::persistence_ids::generate_prefixed_id(event_prefix)?,
            now_unix: unix_now()?,
            transition: command.transition,
        },
    )
    .await?;
    if matches!(command.transition, DiscussionTransition::Resolve) {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_resolved(
                &command.actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &command.discussion_id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
            )
            .with_source(command.source),
        )]);
    }
    let through_position = discussion.last_activity_position;
    publish_timeline_change(
        state,
        &context,
        command.discussion_id.clone(),
        through_position,
    );
    load_discussion_result(
        state,
        &context,
        &command.discussion_id,
        &command.actor_user_id,
    )
    .await
}

pub(crate) async fn reopen_and_reply(
    state: &AppState,
    command: CreateReplyCommand,
) -> Result<ReplyMutationResult, ApiError> {
    let context = mutation_context(
        state,
        &command.owner,
        &command.repo_name,
        &command.request_id,
        &command.actor_user_id,
    )
    .await?;
    let mutation = crate::use_cases::request_discussion_mutation::persist_reopen_and_reply(
        &state.metadata.requests(),
        ReopenAndReplyToRequestDiscussionCommand {
            request_id: context.request.id.clone(),
            discussion_id: command.discussion_id,
            reply_id: crate::persistence_ids::generate_prefixed_id("discussion_reply")?,
            actor_user_id: command.actor_user_id.clone(),
            event_id: crate::persistence_ids::generate_prefixed_id(
                "event_request_discussion_reopened",
            )?,
            client_reply_id: command.client_reply_id,
            body_markdown: command.body_markdown,
            reply_to_reply_id: command.reply_to_reply_id,
            wait_after_reply: command.wait_after_reply,
            now_unix: unix_now()?,
        },
    )
    .await?;
    reply_mutation_result(
        state,
        &context,
        &command.actor_user_id,
        command.source,
        mutation,
    )
    .await
}

pub(crate) async fn mark_read(
    state: &AppState,
    command: MarkDiscussionReadCommand,
) -> Result<MarkDiscussionReadResult, ApiError> {
    let context = mutation_context(
        state,
        &command.owner,
        &command.repo_name,
        &command.request_id,
        &command.actor_user_id,
    )
    .await?;
    ensure_discussion_in_request(state, &context.request.id, &command.discussion_id).await?;
    let read_state = crate::use_cases::request_discussion_mutation::persist_discussion_read(
        &state.metadata.requests(),
        MarkRequestDiscussionReadInput {
            discussion_id: command.discussion_id,
            user_id: command.actor_user_id,
            through_position: command.through_position,
            now_unix: unix_now()?,
        },
    )
    .await?;
    Ok(MarkDiscussionReadResult {
        read_through_position: read_state.read_through_position,
    })
}

pub(crate) async fn first_valid_anchor(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    candidates: Vec<RequestDiscussionAnchor>,
) -> Result<Option<RequestDiscussionAnchor>, ApiError> {
    for anchor in candidates {
        let Some(revision) = state
            .metadata
            .requests()
            .request_revision(&request.id, &anchor.revision_id)
            .await?
        else {
            continue;
        };
        match anchor::ensure_target(state, repo, request, &revision, &anchor).await {
            Ok(()) => return Ok(Some(anchor)),
            Err(error)
                if matches!(
                    error.status(),
                    axum::http::StatusCode::BAD_REQUEST | axum::http::StatusCode::NOT_FOUND
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

async fn mutation_context(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    request_id: &str,
    actor_user_id: &str,
) -> Result<MutationContext, ApiError> {
    let repo = find_read_access(state, owner, repo_name, Some(actor_user_id)).await?;
    let request = state
        .metadata
        .requests()
        .request_by_id(request_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request not found"))?;
    let is_invitee = state
        .metadata
        .requests()
        .request_is_invitee(&request.id, actor_user_id)
        .await?;
    let policy = request_policy(
        &request,
        RequestViewer::new(repo.access.clone(), Some(actor_user_id), is_invitee),
        &repo.views,
    );
    if request.repo_id != repo.record.id || !policy.exact_visible {
        return Err(ApiError::not_found("request not found"));
    }
    Ok(MutationContext {
        can_comment_on_change: policy.permissions.can_comment_on_change,
        repo,
        request,
    })
}

async fn reply_mutation_result(
    state: &AppState,
    context: &MutationContext,
    actor_user_id: &str,
    source: EventSource,
    mutation: CreateRequestDiscussionReplyMutation,
) -> Result<ReplyMutationResult, ApiError> {
    let discussion_id = mutation.discussion.id;
    let reply = mutation.reply;
    if mutation.created {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_reply_created(
                actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &discussion_id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
            )
            .with_source(source),
        )]);
    }
    publish_timeline_change(state, context, discussion_id.clone(), reply.position);
    let discussion = load_discussion_result(state, context, &discussion_id, actor_user_id).await?;
    let (reply, reply_actors) = state
        .metadata
        .requests()
        .request_discussion_reply_read_model(reply)
        .await?;
    Ok(ReplyMutationResult {
        discussion,
        reply,
        reply_actors,
    })
}

async fn load_discussion_result(
    state: &AppState,
    context: &MutationContext,
    discussion_id: &str,
    viewer_user_id: &str,
) -> Result<DiscussionMutationResult, ApiError> {
    let (discussion, actors) = state
        .metadata
        .requests()
        .request_discussion(&context.request.id, discussion_id, Some(viewer_user_id))
        .await?
        .ok_or_else(|| ApiError::not_found("request discussion not found"))?;
    let anchor_projections = request_anchor_projection::project_anchors(
        state,
        &context.repo,
        &context.request,
        context.request.activity_version,
        [&discussion.discussion],
    )
    .await;
    Ok(DiscussionMutationResult {
        discussion,
        actors,
        anchor_projections,
    })
}

fn publish_timeline_change(
    state: &AppState,
    context: &MutationContext,
    discussion_id: String,
    through_position: u64,
) {
    state.after_commit([AfterCommit::request_timeline(
        &context.repo.incarnation(),
        context.request.id.clone(),
        discussion_id,
        through_position,
        context.request.view.clone(),
    )]);
}

async fn ensure_discussion_in_request(
    state: &AppState,
    request_id: &str,
    discussion_id: &str,
) -> Result<(), ApiError> {
    state
        .metadata
        .requests()
        .request_discussion(request_id, discussion_id, None)
        .await?
        .ok_or_else(|| ApiError::not_found("request discussion not found"))?;
    Ok(())
}
