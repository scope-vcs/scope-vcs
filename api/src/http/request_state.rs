mod main_check;
use crate::{auth::Viewer, error::ApiError, persistence::unix_now, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
pub(crate) use main_check::{MainCheckTarget, MainChecks};
use scope_api_contract::{
    RequestAskerResponse, RequestChildrenPageResponse, RequestDetailResponse, RequestLinksResponse,
    RequestResolutionRollupResponse, RequestStateResponse, RequestSummaryResponse,
};
use scope_domain::requests::REQUEST_LIST_DEFAULT_PAGE_SIZE;
use scope_domain::requests::{
    DiffStat, RequestAskOrigin, RequestMergeSubject, RequestMergeability,
    RequestMergeabilityStatus, RequestResolutionRollup, RequestViewer, request_list_mergeability,
    request_policy,
};
use scope_postgres::db::RequestStateSnapshot;
use serde::Deserialize;

pub(crate) async fn get(
    State(state): State<AppState>,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    viewer: Viewer,
) -> Result<Json<RequestStateResponse>, ApiError> {
    let snapshot = load(&state, viewer.user_id(), &owner, &repo_name, &request_id).await?;
    let viewer = self::viewer(&snapshot);
    Ok(Json(RequestStateResponse {
        viewer: snapshot
            .viewer_user_id
            .as_deref()
            .map(|id| super::responses::request_actor_summary_response(id, &snapshot.users))
            .transpose()?,
        detail: full_detail_response(&state, &snapshot).await?,
        checks: super::request_checks::snapshot_response(
            &state,
            &snapshot,
            viewer.clone(),
            unix_now()?,
        )?,
        auto_merge: super::request_auto_merge::snapshot_response(&snapshot, viewer)?,
    }))
}

#[derive(Deserialize)]
pub(crate) struct ChildrenQuery {
    cursor: Option<String>,
    limit: Option<usize>,
}

pub(crate) async fn children(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Query(query): Query<ChildrenQuery>,
) -> Result<Json<RequestChildrenPageResponse>, ApiError> {
    let after_id = query
        .cursor
        .as_deref()
        .map(super::requests::parse_request_id_cursor)
        .transpose()?;
    let user = crate::auth::scope::optional_scope_user(&state, &headers).await?;
    let snapshot = state
        .metadata
        .requests()
        .request_state_snapshot_with_children(
            &owner,
            &repo_name,
            &request_id,
            user.as_ref().map(|user| user.id.as_str()),
            after_id,
            query.limit.unwrap_or(REQUEST_LIST_DEFAULT_PAGE_SIZE),
        )
        .await?;
    Ok(Json(super::responses::request_children_page_response(
        &snapshot.children,
    )?))
}

pub(crate) async fn load(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    request_id: &str,
) -> Result<RequestStateSnapshot, ApiError> {
    let mut snapshot = state
        .metadata
        .requests()
        .request_state_snapshot(owner, repo_name, request_id, viewer_user_id)
        .await?;
    main_check::check(state, &mut snapshot).await?;
    confirm_checks_early(state, &snapshot);
    Ok(snapshot)
}

fn confirm_checks_early(state: &AppState, snapshot: &RequestStateSnapshot) {
    if !matches!(
        mergeability(snapshot, &viewer(snapshot)).status,
        RequestMergeabilityStatus::Ready | RequestMergeabilityStatus::ConflictsNotChecked
    ) {
        return;
    }
    if let (Some(evaluation), Some(connection)) = (
        snapshot.evaluation.as_ref(),
        snapshot.github_connection.as_ref(),
    ) {
        crate::use_cases::github::check_results::confirm_github_checks_early(
            state,
            &snapshot.request,
            evaluation,
            connection,
        );
    }
}

pub(crate) fn mergeability(
    snapshot: &RequestStateSnapshot,
    viewer: &RequestViewer<'_>,
) -> RequestMergeability {
    request_list_mergeability(
        RequestMergeSubject::new(&snapshot.request, &snapshot.view_mains)
            .checked_against(&snapshot.main_check),
        viewer,
        &snapshot.repository.views,
        snapshot.checks_outcome(),
        snapshot.reviews_outcome(),
        snapshot.repository.record.lifecycle_state,
    )
}

pub(crate) async fn diff_stat(
    state: &AppState,
    snapshot: &RequestStateSnapshot,
) -> Result<Option<DiffStat>, ApiError> {
    let policy = request_policy(
        &snapshot.request,
        viewer(snapshot),
        &snapshot.repository.views,
    );
    if !policy.change_visible {
        return Ok(None);
    }
    Ok(
        crate::use_cases::request_diff_stats::readable_request_diff_stats(
            state,
            &snapshot.repository,
            std::slice::from_ref(&snapshot.request.id),
        )
        .await?
        .remove(&snapshot.request.id),
    )
}

pub(crate) async fn full_detail_response(
    state: &AppState,
    snapshot: &RequestStateSnapshot,
) -> Result<RequestDetailResponse, ApiError> {
    detail_response(
        snapshot,
        viewer(snapshot),
        DetailFacts {
            asker: asker_response(snapshot)?,
            diff_stat: diff_stat(state, snapshot).await?,
            links: super::request_links::response(state, snapshot).await?,
        },
    )
}

pub(crate) struct DetailFacts {
    asker: Option<RequestAskerResponse>,
    diff_stat: Option<DiffStat>,
    links: RequestLinksResponse,
}

fn asker_response(
    snapshot: &RequestStateSnapshot,
) -> Result<Option<RequestAskerResponse>, ApiError> {
    match snapshot.request.ask.as_ref().map(|ask| &ask.origin) {
        None
        | Some(RequestAskOrigin::Native {
            asker_user_id: None,
        }) => Ok(None),
        Some(RequestAskOrigin::Native {
            asker_user_id: Some(asker_user_id),
        }) => Ok(Some(RequestAskerResponse::User {
            user: super::responses::request_actor_summary_response(asker_user_id, &snapshot.users)?,
        })),
        Some(RequestAskOrigin::GitHubIssue { .. }) => {
            Ok(snapshot
                .asker
                .as_ref()
                .map(|account| RequestAskerResponse::GitHub {
                    account: super::responses::github_account_response(account),
                }))
        }
    }
}

pub(crate) fn resolution_rollup_response(
    rollup: RequestResolutionRollup,
) -> RequestResolutionRollupResponse {
    RequestResolutionRollupResponse {
        total: rollup.total,
        merged: rollup.merged,
        open: rollup.open,
    }
}

pub(crate) fn viewer(snapshot: &RequestStateSnapshot) -> RequestViewer<'_> {
    RequestViewer::new(
        snapshot.repository.access.clone(),
        snapshot.viewer_user_id.as_deref(),
        snapshot.is_invitee,
    )
}

fn detail_response(
    snapshot: &RequestStateSnapshot,
    viewer: RequestViewer<'_>,
    facts: DetailFacts,
) -> Result<RequestDetailResponse, ApiError> {
    Ok(RequestDetailResponse {
        author: super::responses::recorded_actor_response(
            snapshot.request.author_user_id.as_deref(),
            &snapshot.users,
        )?,
        author_record: snapshot
            .author_record
            .map(super::responses::author_record_response),
        claimer: super::responses::recorded_actor_response(
            snapshot.claimer_user_id.as_deref(),
            &snapshot.users,
        )?,
        closer: super::responses::recorded_actor_response(
            snapshot.request.closed_by_user_id(),
            &snapshot.users,
        )?,
        asker: facts.asker,
        diff_stat: facts.diff_stat.map(super::responses::diff_stat_response),
        resolution_rollup: resolution_rollup_response(RequestResolutionRollup::of(
            snapshot
                .links
                .resolved_by
                .iter()
                .map(|linked| linked.request.state()),
        )),
        links: facts.links,
        stack_navigation: scope_api_contract::RequestStackNavigationResponse {
            parent: snapshot
                .stack_navigation
                .parent
                .clone()
                .map(super::responses::request_stack_parent_response)
                .transpose()?,
            ancestors: snapshot
                .stack_navigation
                .ancestors
                .iter()
                .cloned()
                .map(super::responses::request_stack_node_response)
                .collect::<Result<_, _>>()?,
            ancestors_unavailable: snapshot.stack_navigation.ancestors_unavailable,
            children: super::responses::request_children_page_response(&snapshot.children)?,
        },
        request: summary_response(snapshot, viewer)?,
    })
}

pub(crate) fn summary_response(
    snapshot: &RequestStateSnapshot,
    viewer: RequestViewer<'_>,
) -> Result<RequestSummaryResponse, ApiError> {
    let checks = snapshot.checks_outcome();
    let mut summary = super::responses::request_response(
        snapshot.request.clone(),
        viewer,
        &snapshot.repository.views,
        super::responses::RequestMains {
            viewer_main_oid: snapshot.current_main_oid.as_deref(),
            view_mains: &snapshot.view_mains,
            check: &snapshot.main_check,
        },
        snapshot
            .invitees
            .iter()
            .cloned()
            .map(super::requests::request_invitee_response)
            .collect(),
        super::responses::RequestGateOutcomes {
            checks,
            reviews: snapshot.reviews_outcome(),
        },
        snapshot.repository.record.lifecycle_state,
    )?;
    if snapshot
        .links
        .alternatives
        .iter()
        .any(|peer| peer.request.state() == scope_domain::requests::RequestState::Merged)
    {
        summary.permissions.can_reopen = false;
        summary.permissions.can_submit = false;
    }
    Ok(summary)
}
