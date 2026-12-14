use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError,
    http::extract::find_read_access,
    http::{extract::ScopeCaller, requests::visible_request},
    persistence::unix_now,
    state::AppState,
    use_cases::request_anchor_projection::{self, AnchorProjections},
};
pub(crate) use commands::{
    CreateRequestDiscussionReplyCommand, DiscussionTransition, TransitionRequestDiscussionCommand,
    persist_discussion, persist_discussion_read, persist_discussion_transition, persist_reply,
};
use scope_api_contract::{CreateRequestDiscussionReplyRequest, CreateRequestDiscussionRequest};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        CreateRequestDiscussionInput, LINE_COMMENTS_NEED_SUBMISSION,
        MarkRequestDiscussionReadInput, Request, RequestDiscussionAnchor, request_actor_role,
        request_policy,
    },
};
use scope_postgres::db::{
    RequestDiscussionActors, RequestDiscussionReadModel, RequestDiscussionReplyReadModel,
};
use scope_product_analytics::{EventSource, ProductEvent};

mod anchor;
mod commands;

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

pub(crate) struct MutationContext {
    pub(super) repo: RepositoryAccessContext,
    pub(super) request: Request,
    can_comment_on_change: bool,
    actor_user_id: String,
    source: EventSource,
}

impl MutationContext {
    pub(crate) async fn load(
        state: &AppState,
        ScopeCaller { user, source }: ScopeCaller,
        owner: &str,
        repo_name: &str,
        request_id: &str,
    ) -> Result<Self, ApiError> {
        let actor_user_id = user.id;
        let repo = find_read_access(state, owner, repo_name, Some(&actor_user_id)).await?;
        let (request, viewer) =
            visible_request(state, &repo, Some(&actor_user_id), request_id).await?;
        let can_comment_on_change = request_policy(&request, viewer, &repo.views)
            .permissions
            .can_comment_on_change;
        Ok(Self {
            repo,
            request,
            can_comment_on_change,
            actor_user_id,
            source,
        })
    }
}

pub(crate) async fn create_discussion(
    state: &AppState,
    context: &MutationContext,
    input: CreateRequestDiscussionRequest,
) -> Result<DiscussionMutationResult, ApiError> {
    let anchor = match input.anchor {
        Some(_) if !context.can_comment_on_change => {
            return Err(ApiError::forbidden(LINE_COMMENTS_NEED_SUBMISSION));
        }
        Some(anchor) => Some(anchor::validate(state, context, anchor).await?),
        None => None,
    };
    let mutation = persist_discussion(
        &state.metadata.requests(),
        CreateRequestDiscussionInput {
            request_id: context.request.id.clone(),
            id: crate::persistence::generate_prefixed_id("discussion")?,
            actor_user_id: context.actor_user_id.clone(),
            client_discussion_id: input.client_discussion_id,
            body_markdown: input.body_markdown,
            anchor,
            now_unix: unix_now()?,
        },
    )
    .await?;
    if mutation.created {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_created(
                &context.actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &mutation.discussion.id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
                mutation.discussion.anchor.is_some(),
            )
            .with_source(context.source),
        )]);
    }
    let discussion_id = mutation.discussion.id.clone();
    let through_position = mutation.discussion.last_activity_position;
    publish_timeline_change(state, context, discussion_id.clone(), through_position);
    load_discussion_result(state, context, &discussion_id).await
}

pub(crate) async fn create_reply(
    state: &AppState,
    context: &MutationContext,
    discussion_id: String,
    input: CreateRequestDiscussionReplyRequest,
    reopen: bool,
) -> Result<ReplyMutationResult, ApiError> {
    let id = crate::persistence::generate_prefixed_id("discussion_reply")?;
    let reopen_event_id = reopen
        .then(|| crate::persistence::generate_prefixed_id("event_request_discussion_reopened"))
        .transpose()?;
    let mutation = persist_reply(
        &state.metadata.requests(),
        CreateRequestDiscussionReplyCommand {
            request_id: context.request.id.clone(),
            discussion_id,
            id,
            actor_user_id: context.actor_user_id.clone(),
            client_reply_id: input.client_reply_id,
            body_markdown: input.body_markdown,
            reply_to_reply_id: input.reply_to_reply_id,
            wait_after_reply: input.wait_after_reply,
            now_unix: unix_now()?,
        },
        reopen_event_id,
    )
    .await?;
    let discussion_id = mutation.discussion.id;
    let reply = mutation.reply;
    if mutation.created {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_reply_created(
                &context.actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &discussion_id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
            )
            .with_source(context.source),
        )]);
    }
    publish_timeline_change(state, context, discussion_id.clone(), reply.position);
    let discussion = load_discussion_result(state, context, &discussion_id).await?;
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

pub(crate) async fn transition_discussion(
    state: &AppState,
    context: &MutationContext,
    discussion_id: String,
    transition: DiscussionTransition,
) -> Result<DiscussionMutationResult, ApiError> {
    let event_prefix = match transition {
        DiscussionTransition::Resolve => "event_request_discussion_resolved",
        DiscussionTransition::Reopen => "event_request_discussion_reopened",
    };
    let (discussion, resolution_queued) = persist_discussion_transition(
        &state.metadata.requests(),
        TransitionRequestDiscussionCommand {
            request_id: context.request.id.clone(),
            discussion_id: discussion_id.clone(),
            actor_user_id: context.actor_user_id.clone(),
            event_id: crate::persistence::generate_prefixed_id(event_prefix)?,
            now_unix: unix_now()?,
            transition,
        },
    )
    .await?;
    if resolution_queued {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewBotStatuses)]);
    }
    if matches!(transition, DiscussionTransition::Resolve) {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::discussion_resolved(
                &context.actor_user_id,
                context.repo.incarnation().incarnation_id(),
                &context.request.id,
                &discussion_id,
                context.request.view.clone(),
                request_actor_role(context.repo.access.clone()),
            )
            .with_source(context.source),
        )]);
    }
    let through_position = discussion.last_activity_position;
    publish_timeline_change(state, context, discussion_id.clone(), through_position);
    load_discussion_result(state, context, &discussion_id).await
}

pub(crate) async fn mark_read(
    state: &AppState,
    context: MutationContext,
    discussion_id: String,
    through_position: u64,
) -> Result<u64, ApiError> {
    ensure_discussion_in_request(state, &context.request.id, &discussion_id).await?;
    let read_state = persist_discussion_read(
        &state.metadata.requests(),
        MarkRequestDiscussionReadInput {
            discussion_id,
            user_id: context.actor_user_id,
            through_position,
            now_unix: unix_now()?,
        },
    )
    .await?;
    Ok(read_state.read_through_position)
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

async fn load_discussion_result(
    state: &AppState,
    context: &MutationContext,
    discussion_id: &str,
) -> Result<DiscussionMutationResult, ApiError> {
    let (discussion, actors) = state
        .metadata
        .requests()
        .request_discussion(
            &context.request.id,
            discussion_id,
            Some(&context.actor_user_id),
        )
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

pub(crate) async fn ensure_discussion_in_request(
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
