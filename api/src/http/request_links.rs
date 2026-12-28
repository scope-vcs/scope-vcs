use super::{
    extract::{ActorJson, WithBody},
    request_state::MainCheckTarget,
    requests::referenced_request_ids,
    responses::RequestGateOutcomes,
};
use crate::{
    after_commit::AfterCommit,
    error::ApiError,
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{github::review_bot_statuses::reviews_outcomes, request_checks::checks_outcomes},
};
use axum::{Json, extract::State};
use scope_api_contract::{
    EditRequestLinksRequest, LinkedRequestResponse, RequestDetailResponse, RequestLinksResponse,
};
use scope_domain::requests::{
    RequestChecksOutcome, RequestMergeSubject, RequestReviewsOutcome, RequestViewer,
    VisibleLinkedRequest, request_list_mergeability,
};
use scope_postgres::db::RequestStateSnapshot;

pub(crate) async fn edit(
    State(state): State<AppState>,
    WithBody(actor, Json(input)): ActorJson<EditRequestLinksRequest>,
) -> Result<Json<RequestDetailResponse>, ApiError> {
    let repo_id = &actor.repo.record.id;
    state
        .metadata
        .requests()
        .edit_request_links(
            &actor.request.id,
            &actor.user.id,
            &referenced_request_ids(&state, repo_id, &input.resolve).await?,
            &referenced_request_ids(&state, repo_id, &input.stop_resolving).await?,
            unix_now()?,
        )
        .await?;
    state.after_commit([AfterCommit::request_change(
        &actor.repo.incarnation(),
        &actor.request.view,
        RepoChangeReason::RequestLinksChanged,
    )]);
    let snapshot = actor.snapshot(&state).await?;
    super::request_state::full_detail_response(&state, &snapshot)
        .await
        .map(Json)
}

pub(crate) async fn response(
    state: &AppState,
    snapshot: &RequestStateSnapshot,
) -> Result<RequestLinksResponse, ApiError> {
    let links = &snapshot.links;
    let heads = links
        .shown()
        .filter_map(VisibleLinkedRequest::readable_change)
        .filter_map(crate::use_cases::request_checks::GatedHead::of_request)
        .collect::<Vec<_>>();
    let repo_id = &snapshot.repository.record.id;
    let views = &snapshot.repository.views;
    let (checks, reviews) = if heads.is_empty() {
        Default::default()
    } else {
        (
            checks_outcomes(state, repo_id, &heads).await?,
            reviews_outcomes(state, repo_id, views, &heads).await?,
        )
    };
    let viewer = |linked: &VisibleLinkedRequest| {
        RequestViewer::new(
            snapshot.repository.access.clone(),
            snapshot.viewer_user_id.as_deref(),
            linked.viewer_is_invitee,
        )
    };
    let outcomes = |id: &str| RequestGateOutcomes {
        checks: checks
            .get(id)
            .copied()
            .unwrap_or(RequestChecksOutcome::NotEvaluated),
        reviews: reviews
            .get(id)
            .copied()
            .unwrap_or(RequestReviewsOutcome::Clear),
    };
    let targets = links
        .shown()
        .filter_map(|linked| {
            let request = linked.readable_change()?;
            MainCheckTarget::new(
                &snapshot.repository,
                &request.id,
                request.change.as_ref(),
                RequestMergeSubject::new(request, &snapshot.view_mains),
            )
        })
        .collect();
    let checks_against_main = MainCheckTarget::check_all(
        state,
        &snapshot.repository,
        snapshot.current_main_oid.as_deref(),
        targets,
    )
    .await;
    let linked = |linked: &VisibleLinkedRequest| {
        let request = &linked.request;
        let mut subject = RequestMergeSubject::new(request, &snapshot.view_mains);
        if let Some(check) = checks_against_main.get(&request.id) {
            subject = subject.checked_against(check);
        }
        let outcomes = outcomes(&request.id);
        Ok::<_, ApiError>(LinkedRequestResponse {
            id: request.id.clone(),
            state: Some(request.state().into()),
            revision_id: linked.approach.as_ref().and_then(|a| a.current.clone()),
            handle: request.handle(),
            title: request.title.clone(),
            author: super::responses::recorded_actor_response(
                request.author_user_id.as_deref(),
                &snapshot.users,
            )?,
            status: request_list_mergeability(
                subject,
                &viewer(linked),
                views,
                outcomes.checks,
                outcomes.reviews,
                snapshot.repository.record.lifecycle_state,
            )
            .status
            .into(),
        })
    };
    let mut alternatives = Vec::new();
    let mut derived_from = Vec::new();
    for peer in &links.alternatives {
        let request = linked(peer)?;
        if let Some(revision_id) = peer.approach.as_ref().and_then(|a| a.source.clone()) {
            derived_from.push(scope_api_contract::RequestSourceResponse {
                request: request.clone(),
                revision_id,
            });
        }
        alternatives.push(request);
    }
    Ok(RequestLinksResponse {
        revision_id: snapshot
            .revision
            .as_ref()
            .map(|revision| revision.id.clone()),
        alternatives,
        derived_from,
        resolves: links
            .resolves
            .iter()
            .map(linked)
            .collect::<Result<_, _>>()?,
        resolved_by: links
            .resolved_by
            .iter()
            .map(linked)
            .collect::<Result<_, _>>()?,
        close_named: links.close_named.as_ref().map(linked).transpose()?,
    })
}
