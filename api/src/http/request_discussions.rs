use crate::{
    auth::Viewer,
    error::ApiError,
    http::{
        extract::{CallerJson, RequestPath, ScopeCaller, VisibleRequest, WithBody, paginate},
        responses::*,
    },
    state::AppState,
    use_cases::{
        request_anchor_projection::{self, AnchorProjection, AnchorProjections},
        request_discussion_mutation::{
            self, DiscussionMutationResult, DiscussionTransition, MutationContext,
            ensure_discussion_in_request,
        },
    },
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use scope_api_contract::{
    CreateRequestDiscussionReplyRequest, CreateRequestDiscussionRequest, GitHubAccountResponse,
    GitOid, MarkRequestDiscussionReadRequest, RequestActivityPageResponse, RequestDiscussionAnchor,
    RequestDiscussionAuthorResponse, RequestDiscussionChangesResponse,
    RequestDiscussionLatestPosition, RequestDiscussionLineRange, RequestDiscussionMutationResponse,
    RequestDiscussionPageResponse, RequestDiscussionReadResponse,
    RequestDiscussionRepliesPageResponse, RequestDiscussionReplyMutationResponse,
    RequestDiscussionReplyReferenceResponse, RequestDiscussionReplyResponse,
    RequestDiscussionResolverResponse, RequestDiscussionSummaryResponse,
};
use scope_domain::requests::{
    REQUEST_ACTIVITY_PAGE_MAX_EVENTS, RequestDiscussionAuthor, RequestDiscussionResolver,
    RequestLinePosition, request_policy,
};
use scope_postgres::db::RequestDiscussionActors;
use serde::Deserialize;

type DiscussionPath = Path<(String, String, String, String)>;

const DEFAULT_DISCUSSION_LIMIT: usize = 25;
const MAX_DISCUSSION_LIMIT: usize = 100;
const DEFAULT_REPLY_LIMIT: u64 = 50;
const MAX_REPLY_LIMIT: u64 = 100;

#[derive(Debug, Deserialize)]
pub(crate) struct DiscussionListQuery {
    pub(crate) cursor: Option<String>,
    pub(crate) discussion: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) revision: Option<String>,
    pub(crate) commit: Option<String>,
    pub(crate) include_revision_anchor: Option<bool>,
    pub(crate) include_carried_line_anchors: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DiscussionChangesQuery {
    after: Option<u64>,
    limit: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DiscussionRepliesQuery {
    before: Option<u64>,
    limit: Option<u64>,
    reply: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ActivityQuery {
    after: Option<u64>,
    latest: Option<bool>,
    limit: Option<usize>,
}

pub(crate) async fn list_discussions(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    Query(query): Query<DiscussionListQuery>,
    viewer: Viewer,
) -> Result<Json<RequestDiscussionPageResponse>, ApiError> {
    let visible = VisibleRequest::load(&state, viewer, &owner, &repo_name, &request_id).await?;
    let request = &visible.request;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_DISCUSSION_LIMIT)
        .clamp(1, MAX_DISCUSSION_LIMIT);
    let cursor = query
        .cursor
        .as_deref()
        .map(parse_discussion_cursor)
        .transpose()?;
    if query.commit.is_some() && query.revision.is_none() {
        return Err(ApiError::bad_request(
            "filtering discussions by commit requires a revision",
        ));
    }
    let commit_oid = query
        .commit
        .map(GitOid::try_from)
        .transpose()
        .map_err(ApiError::bad_request)?
        .map(String::from);
    let snapshot_version = cursor
        .as_ref()
        .map(|cursor| cursor.snapshot_version)
        .unwrap_or(request.activity_version);
    let include_carried_line_anchors = match query.revision.as_deref() {
        Some(revision_id)
            if query.include_carried_line_anchors == Some(true) && commit_oid.is_none() =>
        {
            request_anchor_projection::latest_revision_through(&state, request, snapshot_version)
                .await
                .is_some_and(|latest| latest.id == revision_id)
        }
        _ => false,
    };
    let batch = state
        .metadata
        .requests()
        .request_discussions_page(scope_postgres::db::RequestDiscussionsPageQuery {
            request_id: &request.id,
            viewer_user_id: visible.user_id(),
            snapshot_version,
            cursor: cursor
                .as_ref()
                .map(|cursor| (cursor.position, cursor.id.clone())),
            discussion_id: query.discussion.as_deref(),
            anchor_revision_id: query.revision.as_deref(),
            anchor_commit_oid: commit_oid.as_deref(),
            include_revision_anchor: query.include_revision_anchor.unwrap_or(false),
            include_carried_line_anchors,
            limit: (limit + 1) as u64,
        })
        .await?;
    let (discussions, next_cursor) = paginate(batch.discussions, limit, |model| {
        format!(
            "{snapshot_version}:{}:{}",
            model.discussion.opened_position, model.discussion.id
        )
    });
    let projection = DiscussionProjection {
        state: &state,
        visible: &visible,
        through_position: snapshot_version,
    };
    let discussions = discussion_summaries(&projection, discussions, &batch.actors).await?;
    Ok(Json(RequestDiscussionPageResponse {
        discussions,
        next_cursor,
        snapshot_version,
    }))
}

pub(crate) async fn create_discussion(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    WithBody(caller, Json(input)): CallerJson<CreateRequestDiscussionRequest>,
) -> Result<Json<RequestDiscussionMutationResponse>, ApiError> {
    let context = MutationContext::load(&state, caller, &owner, &repo_name, &request_id).await?;
    let result = request_discussion_mutation::create_discussion(&state, &context, input).await?;
    let discussion = mutation_discussion_response(result)?;
    Ok(Json(RequestDiscussionMutationResponse { discussion }))
}

pub(crate) async fn list_replies(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id, discussion_id)): DiscussionPath,
    Query(query): Query<DiscussionRepliesQuery>,
    viewer: Viewer,
) -> Result<Json<RequestDiscussionRepliesPageResponse>, ApiError> {
    VisibleRequest::load(&state, viewer, &owner, &repo_name, &request_id).await?;
    ensure_discussion_in_request(&state, &request_id, &discussion_id).await?;
    if let Some(reply_id) = query.reply.as_deref() {
        if query.before.is_some() {
            return Err(ApiError::bad_request(
                "reply and before cannot be used together",
            ));
        }
        let replies = match state
            .metadata
            .requests()
            .request_discussion_reply(&discussion_id, reply_id)
            .await?
        {
            Some((reply, actors)) => vec![reply_response(reply, &actors)?],
            None => Vec::new(),
        };
        return Ok(Json(RequestDiscussionRepliesPageResponse {
            replies,
            next_before_position: None,
        }));
    }
    let limit = query
        .limit
        .unwrap_or(DEFAULT_REPLY_LIMIT)
        .clamp(1, MAX_REPLY_LIMIT);
    let (mut replies, actors) = state
        .metadata
        .requests()
        .request_discussion_replies(&discussion_id, query.before, limit + 1)
        .await?;
    let has_more = replies.len() as u64 > limit;
    if has_more {
        replies.remove(0);
    }
    let next_before_position = has_more
        .then(|| replies.first().map(|model| model.reply.position))
        .flatten();
    let replies = replies
        .into_iter()
        .map(|reply| reply_response(reply, &actors))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(RequestDiscussionRepliesPageResponse {
        replies,
        next_before_position,
    }))
}

pub(crate) async fn create_reply(
    State(state): State<AppState>,
    Path(path): DiscussionPath,
    WithBody(caller, Json(input)): CallerJson<CreateRequestDiscussionReplyRequest>,
) -> Result<Json<RequestDiscussionReplyMutationResponse>, ApiError> {
    reply(&state, path, caller, input, false).await
}

pub(crate) async fn reopen_and_reply(
    State(state): State<AppState>,
    Path(path): DiscussionPath,
    WithBody(caller, Json(input)): CallerJson<CreateRequestDiscussionReplyRequest>,
) -> Result<Json<RequestDiscussionReplyMutationResponse>, ApiError> {
    reply(&state, path, caller, input, true).await
}

async fn reply(
    state: &AppState,
    (owner, repo_name, request_id, discussion_id): (String, String, String, String),
    caller: ScopeCaller,
    input: CreateRequestDiscussionReplyRequest,
    reopen: bool,
) -> Result<Json<RequestDiscussionReplyMutationResponse>, ApiError> {
    let context = MutationContext::load(state, caller, &owner, &repo_name, &request_id).await?;
    let result =
        request_discussion_mutation::create_reply(state, &context, discussion_id, input, reopen)
            .await?;
    let discussion = mutation_discussion_response(result.discussion)?;
    let reply = reply_response(result.reply, &result.reply_actors)?;
    Ok(Json(RequestDiscussionReplyMutationResponse {
        discussion,
        reply,
    }))
}

pub(crate) async fn resolve_discussion(
    State(state): State<AppState>,
    Path(path): DiscussionPath,
    caller: ScopeCaller,
) -> Result<Json<RequestDiscussionMutationResponse>, ApiError> {
    transition_discussion(&state, path, caller, DiscussionTransition::Resolve).await
}

pub(crate) async fn reopen_discussion(
    State(state): State<AppState>,
    Path(path): DiscussionPath,
    caller: ScopeCaller,
) -> Result<Json<RequestDiscussionMutationResponse>, ApiError> {
    transition_discussion(&state, path, caller, DiscussionTransition::Reopen).await
}

async fn transition_discussion(
    state: &AppState,
    (owner, repo_name, request_id, discussion_id): (String, String, String, String),
    caller: ScopeCaller,
    transition: DiscussionTransition,
) -> Result<Json<RequestDiscussionMutationResponse>, ApiError> {
    let context = MutationContext::load(state, caller, &owner, &repo_name, &request_id).await?;
    let result = request_discussion_mutation::transition_discussion(
        state,
        &context,
        discussion_id,
        transition,
    )
    .await?;
    let discussion = mutation_discussion_response(result)?;
    Ok(Json(RequestDiscussionMutationResponse { discussion }))
}

pub(crate) async fn mark_read(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id, discussion_id)): DiscussionPath,
    WithBody(caller, Json(input)): CallerJson<MarkRequestDiscussionReadRequest>,
) -> Result<Json<RequestDiscussionReadResponse>, ApiError> {
    let context = MutationContext::load(&state, caller, &owner, &repo_name, &request_id).await?;
    let read_through_position = request_discussion_mutation::mark_read(
        &state,
        context,
        discussion_id,
        input.through_position,
    )
    .await?;
    Ok(Json(RequestDiscussionReadResponse {
        read_through_position,
    }))
}

pub(crate) async fn changed_discussions(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    Query(query): Query<DiscussionChangesQuery>,
    viewer: Viewer,
) -> Result<Json<RequestDiscussionChangesResponse>, ApiError> {
    let visible = VisibleRequest::load(&state, viewer, &owner, &repo_name, &request_id).await?;
    let request = &visible.request;
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let batch = state
        .metadata
        .requests()
        .changed_request_discussions(
            &request.id,
            visible.user_id(),
            query.after.unwrap_or(0),
            limit + 1,
        )
        .await?;
    let (discussions, more) = paginate(batch.discussions, limit as usize, |_| ());
    let through_position = discussions
        .last()
        .map(|model| model.discussion.last_activity_position)
        .unwrap_or(request.activity_version);
    let projection = DiscussionProjection {
        state: &state,
        visible: &visible,
        through_position: request.activity_version,
    };
    let discussions = discussion_summaries(&projection, discussions, &batch.actors).await?;
    Ok(Json(RequestDiscussionChangesResponse {
        discussions,
        through_position,
        has_more: more.is_some(),
    }))
}

pub(crate) async fn activity(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): RequestPath,
    Query(query): Query<ActivityQuery>,
    viewer: Viewer,
) -> Result<Json<RequestActivityPageResponse>, ApiError> {
    let visible = VisibleRequest::load(&state, viewer, &owner, &repo_name, &request_id).await?;
    let (repo, request) = (&visible.repo, &visible.request);
    let policy = request_policy(request, visible.request_viewer(), &repo.views);
    if !policy.activity_stream_visible {
        return Err(ApiError::not_found("request not found"));
    }
    let latest = query.latest.unwrap_or(false);
    let limit = query
        .limit
        .unwrap_or(REQUEST_ACTIVITY_PAGE_MAX_EVENTS)
        .clamp(1, REQUEST_ACTIVITY_PAGE_MAX_EVENTS);
    let mut events = if latest {
        state
            .metadata
            .requests()
            .latest_request_events(&request.id, limit as u64)
            .await?
    } else {
        state
            .metadata
            .requests()
            .request_events_after_position(&request.id, query.after.unwrap_or(0), limit as u64)
            .await?
    };
    let last_position = events.last().map(|event| event.position);
    if !policy.change_visible {
        events = events
            .into_iter()
            .filter_map(|event| event.with_change_hidden(request.main_ancestor_oid()))
            .collect();
    }
    let users = state
        .metadata
        .auth()
        .users_by_ids(
            events
                .iter()
                .filter_map(|event| event.actor_user_id.clone()),
        )
        .await?;
    let through_position = if latest {
        request.activity_version
    } else {
        last_position.unwrap_or(request.activity_version)
    };
    let events = events
        .into_iter()
        .map(|event| {
            let actor = recorded_actor_response(event.actor_user_id.as_deref(), &users)?;
            request_event_response(event, actor, &repo.access, &repo.views)
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Json(RequestActivityPageResponse {
        events,
        through_position,
    }))
}

fn mutation_discussion_response(
    result: DiscussionMutationResult,
) -> Result<RequestDiscussionSummaryResponse, ApiError> {
    let anchor = discussion_anchor_response(
        result.discussion.discussion.anchor.clone(),
        result
            .anchor_projections
            .get(&result.discussion.discussion.id),
        result.discussion.anchor_revision_position,
    )?;
    discussion_summary(result.discussion, &result.actors, anchor)
}

fn discussion_summary(
    model: scope_postgres::db::RequestDiscussionReadModel,
    actors: &scope_postgres::db::RequestDiscussionActors,
    anchor: Option<RequestDiscussionAnchor>,
) -> Result<RequestDiscussionSummaryResponse, ApiError> {
    Ok(RequestDiscussionSummaryResponse {
        id: model.discussion.id,
        request_id: model.discussion.request_id,
        client_discussion_id: model.discussion.client_discussion_id,
        opened_position: model.discussion.opened_position,
        last_activity_position: model.discussion.last_activity_position,
        author: author_response(&model.discussion.author, actors)?,
        body_markdown: model.discussion.body_markdown,
        anchor,
        status: model.discussion.status.into(),
        reply_count: model.reply_count,
        read_through_position: model.read_through_position,
        unread_count: model.unread_count,
        latest_replies: model
            .latest_replies
            .into_iter()
            .map(|reply| reply_response(reply, actors))
            .collect::<Result<Vec<_>, _>>()?,
        created_at_unix: model.discussion.created_at_unix,
        resolved_at_unix: model.discussion.resolved_at_unix,
        resolved_by: resolver_response(model.discussion.resolved_by.as_ref(), actors)?,
    })
}

struct DiscussionProjection<'a> {
    state: &'a AppState,
    visible: &'a VisibleRequest,
    through_position: u64,
}

async fn discussion_summaries(
    projection: &DiscussionProjection<'_>,
    models: Vec<scope_postgres::db::RequestDiscussionReadModel>,
    actors: &scope_postgres::db::RequestDiscussionActors,
) -> Result<Vec<RequestDiscussionSummaryResponse>, ApiError> {
    let projections: AnchorProjections = request_anchor_projection::project_anchors(
        projection.state,
        &projection.visible.repo,
        &projection.visible.request,
        projection.through_position,
        models.iter().map(|model| &model.discussion),
    )
    .await;
    let mut summaries = Vec::with_capacity(models.len());
    for model in models {
        let anchor = discussion_anchor_response(
            model.discussion.anchor.clone(),
            projections.get(&model.discussion.id),
            model.anchor_revision_position,
        )?;
        summaries.push(discussion_summary(model, actors, anchor)?);
    }
    Ok(summaries)
}

fn discussion_anchor_response(
    anchor: Option<scope_domain::requests::RequestDiscussionAnchor>,
    projection: Option<&AnchorProjection>,
    revision_position: Option<u64>,
) -> Result<Option<RequestDiscussionAnchor>, ApiError> {
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let revision_position = revision_position.ok_or_else(|| {
        ApiError::internal_message(format!(
            "request discussion anchor references unknown revision {}",
            anchor.revision_id
        ))
    })?;
    let projection = projection.filter(|projection| projection.context_visible);
    let latest = projection
        .and_then(|projection| projection.latest.as_ref())
        .map(|latest| match latest.position {
            RequestLinePosition::Mapped(range) => RequestDiscussionLatestPosition::Mapped {
                revision_id: latest.revision_id.clone(),
                start_line: range.start_line(),
                end_line: range.end_line(),
            },
            RequestLinePosition::Outdated => RequestDiscussionLatestPosition::Outdated {
                revision_id: latest.revision_id.clone(),
            },
        });
    let visible = projection.is_some();
    Ok(Some(RequestDiscussionAnchor {
        revision_id: anchor.revision_id,
        revision_position,
        commit_oid: anchor.commit_oid.filter(|_| visible),
        path: anchor
            .path
            .filter(|_| visible)
            .map(|path| path.as_str().to_string()),
        lines: anchor
            .lines
            .filter(|_| visible)
            .map(|lines| RequestDiscussionLineRange {
                side: lines.side.into(),
                start_line: lines.range.start_line(),
                end_line: lines.range.end_line(),
            }),
        latest,
    }))
}

fn reply_response(
    model: scope_postgres::db::RequestDiscussionReplyReadModel,
    actors: &scope_postgres::db::RequestDiscussionActors,
) -> Result<RequestDiscussionReplyResponse, ApiError> {
    let reply_to = model
        .reply_to
        .map(|target| {
            Ok::<_, ApiError>(RequestDiscussionReplyReferenceResponse {
                id: target.id,
                position: target.position,
                author: author_response(&target.author, actors)?,
                body_markdown: target.body_markdown,
            })
        })
        .transpose()?;
    let reply = model.reply;
    Ok(RequestDiscussionReplyResponse {
        id: reply.id,
        discussion_id: reply.discussion_id,
        position: reply.position,
        author: author_response(&reply.author, actors)?,
        body_markdown: reply.body_markdown,
        reply_to,
        created_at_unix: reply.created_at_unix,
    })
}

#[derive(Debug)]
struct DiscussionCursor {
    snapshot_version: u64,
    position: u64,
    id: String,
}

fn parse_discussion_cursor(value: &str) -> Result<DiscussionCursor, ApiError> {
    let mut parts = value.splitn(3, ':');
    let snapshot_version = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?;
    let position = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?;
    let id = parts
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid discussion cursor"))?
        .to_string();
    Ok(DiscussionCursor {
        snapshot_version,
        position,
        id,
    })
}

fn author_response(
    author: &RequestDiscussionAuthor,
    actors: &RequestDiscussionActors,
) -> Result<Option<RequestDiscussionAuthorResponse>, ApiError> {
    Ok(match author {
        RequestDiscussionAuthor::User(user_id) => {
            let user = user(user_id, actors)?;
            Some(RequestDiscussionAuthorResponse::User {
                id: user.id.clone(),
                handle: user.handle.clone(),
            })
        }
        RequestDiscussionAuthor::DeletedUser => None,
        RequestDiscussionAuthor::GitHub {
            github_account_id,
            source_url,
        } => Some(RequestDiscussionAuthorResponse::GitHub {
            account: github_account(*github_account_id, actors)?,
            source_url: source_url.clone(),
        }),
    })
}

fn resolver_response(
    resolver: Option<&RequestDiscussionResolver>,
    actors: &RequestDiscussionActors,
) -> Result<Option<RequestDiscussionResolverResponse>, ApiError> {
    resolver
        .map(|resolver| {
            Ok(match resolver {
                RequestDiscussionResolver::User(user_id) => {
                    let user = user(user_id, actors)?;
                    RequestDiscussionResolverResponse::User {
                        id: user.id.clone(),
                        handle: user.handle.clone(),
                    }
                }
                RequestDiscussionResolver::GitHub(github_account_id) => {
                    RequestDiscussionResolverResponse::GitHub {
                        account: github_account(*github_account_id, actors)?,
                    }
                }
            })
        })
        .transpose()
}

fn user<'a>(
    user_id: &str,
    actors: &'a RequestDiscussionActors,
) -> Result<&'a scope_domain::account::UserAccount, ApiError> {
    actors
        .users
        .get(user_id)
        .ok_or_else(|| ApiError::internal_message("request discussion actor was not persisted"))
}

fn github_account(
    github_account_id: u64,
    actors: &RequestDiscussionActors,
) -> Result<GitHubAccountResponse, ApiError> {
    actors
        .github_accounts
        .get(&github_account_id)
        .map(crate::http::responses::github_account_response)
        .ok_or_else(|| ApiError::internal_message("request discussion GitHub account is missing"))
}
