use super::{
    extract::{ActorJson, WithBody},
    request_state::Retarget,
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
    state.after_commit([AfterCommit::request_summary(
        &actor.repo.incarnation(),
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
    let candidates = links
        .shown()
        .filter_map(|linked| {
            let request = linked.readable_change()?;
            Retarget::candidate(
                &snapshot.repository,
                &request.id,
                request.change.as_ref(),
                RequestMergeSubject::new(request, &snapshot.view_mains),
                &viewer(linked),
                outcomes(&request.id),
            )
        })
        .collect();
    let statuses = Retarget::statuses(
        state,
        &snapshot.repository,
        snapshot.current_main_oid.as_deref(),
        candidates,
    )
    .await;
    let linked = |linked: &VisibleLinkedRequest| {
        let request = &linked.request;
        let mut subject = RequestMergeSubject::new(request, &snapshot.view_mains);
        if let Some(status) = statuses.get(&request.id) {
            subject.stack_status = Some(*status);
        }
        let outcomes = outcomes(&request.id);
        Ok::<_, ApiError>(LinkedRequestResponse {
            id: request.id.clone(),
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
    Ok(RequestLinksResponse {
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
