use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::{ApiError, ErrorKind},
    http::request_state::MainCheckTarget,
    persistence::generate_prefixed_id,
    persistence::unix_now,
    state::AppState,
    use_cases::{
        request_checks,
        request_merge::{self, MergeRequestCommand, RequestMergeFailure},
    },
};
use scope_domain::{
    repository::{RepoRecord, RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{
        Request, RequestActorRole, RequestAutoMergeIntent, RequestAutoMergeReadiness,
        RequestAutoMergeStopReason, RequestMainCheck, RequestMergeSubject, RequestState,
        RequestViewMains, RequestViewer, StoppedAutoMergeIntent, request_auto_merge_readiness,
        request_policy,
    },
};
use scope_postgres::db::{AuthorizeRequestAutoMergeCommand, CancelRequestAutoMergeCommand};
use scope_product_analytics::{EventSource, ProductEvent};

pub(crate) struct AutoMergeActor<'a> {
    pub(crate) user_id: &'a str,
    pub(crate) role: RequestActorRole,
    pub(crate) source: EventSource,
}

pub(crate) async fn authorize(
    state: &AppState,
    request_id: &str,
    actor: AutoMergeActor<'_>,
    expected_revision_id: String,
    expected_head_oid: String,
) -> Result<(), ApiError> {
    let mutation = state
        .metadata
        .requests()
        .authorize_request_auto_merge(AuthorizeRequestAutoMergeCommand {
            request_id: request_id.to_string(),
            actor_user_id: actor.user_id.to_string(),
            expected_revision_id,
            expected_head_oid,
            intent_id: generate_prefixed_id("auto_merge")?,
            event_id: generate_prefixed_id("event_auto_merge")?,
            now_unix: unix_now()?,
        })
        .await?;
    publish_change(state, &mutation.intent).await?;
    state.after_commit([
        AfterCommit::Analytics(
            ProductEvent::request_auto_merge_authorized(
                actor.user_id,
                &mutation.intent.repository_incarnation_id,
                &mutation.request.id,
                mutation.request.view.clone(),
                actor.role,
            )
            .with_source(actor.source),
        ),
        AfterCommit::Wake(Wakeup::AutoMerge),
    ]);
    Ok(())
}

pub(crate) async fn cancel(
    state: &AppState,
    request_id: &str,
    actor: AutoMergeActor<'_>,
    expected_intent_id: String,
) -> Result<(), ApiError> {
    let mutation = state
        .metadata
        .requests()
        .cancel_request_auto_merge(CancelRequestAutoMergeCommand {
            request_id: request_id.to_string(),
            actor_user_id: actor.user_id.to_string(),
            expected_intent_id,
            event_id: generate_prefixed_id("event_auto_merge")?,
            now_unix: unix_now()?,
        })
        .await?;
    publish_change(state, &mutation.intent).await?;
    state.after_commit([AfterCommit::Analytics(
        ProductEvent::request_auto_merge_canceled(
            actor.user_id,
            &mutation.intent.repository_incarnation_id,
            &mutation.request.id,
            mutation.request.view.clone(),
            actor.role,
        )
        .with_source(actor.source),
    )]);
    Ok(())
}

async fn publish_change(state: &AppState, intent: &RequestAutoMergeIntent) -> Result<(), ApiError> {
    let incarnation =
        RepositoryIncarnation::new(&intent.repo_id, &intent.repository_incarnation_id)
            .map_err(ApiError::internal)?;
    state
        .after_commit_request_state(&incarnation, &intent.request_id)
        .await;
    Ok(())
}

pub(crate) async fn wake_waiting(state: &AppState, request_id: &str) {
    if let Err(error) = state
        .metadata
        .requests()
        .make_request_auto_merge_due(request_id)
        .await
    {
        tracing::warn!(request_id, %error,
            "could not make a waiting auto-merge due; the periodic pass picks it up");
    }
    state.after_commit([AfterCommit::Wake(Wakeup::AutoMerge)]);
}

const CLAIM_SECONDS: u64 = 10 * 60;
const BATCH_SIZE: u64 = 8;
const CHECK_AGAIN_SECONDS: u64 = 5;

pub(crate) async fn reconcile_once(state: &AppState, now_unix: u64) -> Result<usize, ApiError> {
    let claims = state
        .metadata
        .requests()
        .claim_due_request_auto_merges(scope_postgres::db::ClaimDueRequestAutoMergesCommand {
            now_unix,
            lease_expires_at_unix: now_unix.saturating_add(CLAIM_SECONDS),
            limit: BATCH_SIZE,
        })
        .await?;
    let count = claims.len();
    for claim in claims {
        if let Err(error) = reconcile_claim(state, &claim, now_unix).await {
            tracing::warn!(intent_id = %claim.intent.id, error = %error.operator_diagnostic(),
                "request auto-merge attempt failed; retrying");
            if let Err(release_error) =
                release(state, &claim, now_unix, Some(error.into_public_message())).await
            {
                tracing::warn!(intent_id = %claim.intent.id,
                    error = %release_error.operator_diagnostic(),
                    "could not release request auto-merge claim; lease will expire");
            }
        }
    }
    Ok(count)
}

async fn reconcile_claim(
    state: &AppState,
    claim: &scope_postgres::db::ClaimedRequestAutoMerge,
    now_unix: u64,
) -> Result<(), ApiError> {
    let Some((repo, request)) = authorized_request(state, claim, now_unix).await? else {
        return Ok(());
    };
    let checks = request_checks::checks_view(state, &repo, &request).await?;
    if authorized_request(state, claim, now_unix).await?.is_none() {
        return Ok(());
    }
    let context = crate::http::extract::find_read_access(
        state,
        &claim.owner,
        &claim.name,
        Some(&claim.intent.actor_user_id),
    )
    .await?;
    let viewer = RequestViewer::new(
        context.access.clone(),
        Some(&claim.intent.actor_user_id),
        false,
    );
    let view_mains = state
        .metadata
        .requests()
        .request_view_mains(&request.repo_id)
        .await?;
    let main_check = main_check(state, &context, &request, &view_mains).await?;
    let gate =
        scope_domain::requests::evaluate_merge_gate(scope_domain::requests::MergeGateInput {
            repository_lifecycle: context.record.lifecycle_state,
            subject: RequestMergeSubject::new(&request, &view_mains).checked_against(&main_check),
            viewer: &viewer,
            views: &context.views,
            checks: checks.outcome,
            reviews: state
                .metadata
                .requests()
                .request_reviews_outcome(&request, &context.views)
                .await?,
        });
    match request_auto_merge_readiness(gate) {
        RequestAutoMergeReadiness::Waiting(_) => {
            return release(state, claim, now_unix, None).await;
        }
        RequestAutoMergeReadiness::Stop(reason) => {
            return stop(state, claim, reason, now_unix).await;
        }
        RequestAutoMergeReadiness::Ready => {}
    }
    let command = MergeRequestCommand {
        owner: claim.owner.clone(),
        repo_name: claim.name.clone(),
        request_id: claim.intent.request_id.clone(),
        actor_user_id: claim.intent.actor_user_id.clone(),
        expected_head_oid: None,
        expected_alternative_revision_ids: Vec::new(),
        expected_auto_merge: Some(scope_postgres::db::ExpectedRequestAutoMerge {
            intent_id: claim.intent.id.clone(),
            revision_id: claim.intent.revision_id.clone(),
            head_oid: claim.intent.head_oid.clone(),
            claim_token: claim.claim_token.clone(),
            fulfilled_event_id: generate_prefixed_id("event_auto_merge_fulfilled")?,
        }),
        source: EventSource::AutoMerge,
    };
    match request_merge::merge_request_inner(state, &command).await {
        Ok(_) => {
            tracing::info!(intent_id = %claim.intent.id, request_id = %claim.intent.request_id,
                "request merged automatically");
            Ok(())
        }
        Err(failure) => {
            let error = failure.error();
            let stop_reason = match (&failure, error.kind) {
                (_, ErrorKind::Forbidden | ErrorKind::Unauthorized) => {
                    Some(RequestAutoMergeStopReason::AccessRevoked)
                }
                (RequestMergeFailure::MergeConflict(_), _) => {
                    Some(RequestAutoMergeStopReason::MergeConflict)
                }
                _ => None,
            };
            if let Some(reason) = stop_reason {
                stop(state, claim, reason, now_unix).await
            } else {
                tracing::warn!(intent_id = %claim.intent.id, error = %error.operator_diagnostic(),
                    "request auto-merge deferred");
                release(
                    state,
                    claim,
                    now_unix,
                    Some(error.clone().into_public_message()),
                )
                .await
            }
        }
    }
}

async fn main_check(
    state: &AppState,
    context: &RepositoryAccessContext,
    request: &Request,
    view_mains: &RequestViewMains,
) -> Result<RequestMainCheck, ApiError> {
    let main = state
        .metadata
        .repositories()
        .repository_main_oid(context)
        .await?;
    let target = MainCheckTarget::new(
        context,
        &request.id,
        request.change.as_ref(),
        RequestMergeSubject::new(request, view_mains),
    );
    Ok(MainCheckTarget::check_all(
        state,
        context,
        main.as_deref(),
        target.into_iter().collect(),
    )
    .await
    .remove(&request.id)
    .unwrap_or_default())
}

async fn authorized_request(
    state: &AppState,
    claim: &scope_postgres::db::ClaimedRequestAutoMerge,
    now_unix: u64,
) -> Result<Option<(RepoRecord, Request)>, ApiError> {
    let store = state.metadata.requests();
    if !store
        .request_auto_merge_intent(&claim.intent.request_id)
        .await?
        .is_some_and(|intent| intent.id == claim.intent.id && intent.is_active())
    {
        return Ok(None);
    }
    let access = state
        .metadata
        .repositories()
        .repository_read_access(&claim.owner, &claim.name, Some(&claim.intent.actor_user_id))
        .await?;
    let Some(access) = access else {
        stop(
            state,
            claim,
            RequestAutoMergeStopReason::AccessRevoked,
            now_unix,
        )
        .await?;
        return Ok(None);
    };
    let request = store
        .request_by_id(&claim.intent.request_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request not found"))?;
    if request.state() != RequestState::Open {
        stop(
            state,
            claim,
            RequestAutoMergeStopReason::RequestClosed,
            now_unix,
        )
        .await?;
        return Ok(None);
    }
    let actor_can_merge = request_policy(
        &request,
        RequestViewer::new(
            access.access.clone(),
            Some(&claim.intent.actor_user_id),
            false,
        ),
        &access.views,
    )
    .permissions
    .can_merge;
    if !actor_can_merge {
        stop(
            state,
            claim,
            RequestAutoMergeStopReason::AccessRevoked,
            now_unix,
        )
        .await?;
        return Ok(None);
    }
    let revision = store.latest_request_revision(&request.id).await?;
    if request.repo_id != claim.intent.repo_id
        || access.record.incarnation_id != claim.intent.repository_incarnation_id
        || request.head_oid() != Some(claim.intent.head_oid.as_str())
        || !revision.is_some_and(|revision| {
            revision.id == claim.intent.revision_id
                && revision.new_head_oid == claim.intent.head_oid
        })
    {
        stop(
            state,
            claim,
            RequestAutoMergeStopReason::RequestChanged,
            now_unix,
        )
        .await?;
        return Ok(None);
    }
    Ok(Some((access.record, request)))
}

async fn release(
    state: &AppState,
    claim: &scope_postgres::db::ClaimedRequestAutoMerge,
    now_unix: u64,
    last_error: Option<String>,
) -> Result<(), ApiError> {
    let delay = if last_error.is_some() {
        CHECK_AGAIN_SECONDS
            .saturating_mul(1_u64 << claim.attempt.min(6))
            .min(300)
    } else {
        CHECK_AGAIN_SECONDS
    };
    state
        .metadata
        .requests()
        .release_request_auto_merge_claim(scope_postgres::db::ReleaseRequestAutoMergeClaimCommand {
            intent_id: claim.intent.id.clone(),
            claim_token: claim.claim_token.clone(),
            next_attempt_at_unix: now_unix.saturating_add(delay),
            last_error,
            now_unix,
        })
        .await?;
    Ok(())
}

async fn stop(
    state: &AppState,
    claim: &scope_postgres::db::ClaimedRequestAutoMerge,
    reason: RequestAutoMergeStopReason,
    now_unix: u64,
) -> Result<(), ApiError> {
    if let Some(mutation) = state
        .metadata
        .requests()
        .stop_claimed_request_auto_merge(scope_postgres::db::StopClaimedRequestAutoMergeCommand {
            intent_id: claim.intent.id.clone(),
            claim_token: claim.claim_token.clone(),
            reason,
            event_id: generate_prefixed_id("event_auto_merge_stopped")?,
            now_unix,
        })
        .await?
    {
        publish_change(state, &mutation.intent).await?;
        after_auto_merges_stopped(state, mutation.stopped());
    }
    Ok(())
}

pub(crate) fn after_auto_merges_stopped(
    state: &AppState,
    stopped: impl IntoIterator<Item = StoppedAutoMergeIntent>,
) {
    state.after_commit(stopped.into_iter().map(|stopped| {
        AfterCommit::Analytics(ProductEvent::request_auto_merge_stopped(
            &stopped.repository_incarnation_id,
            &stopped.request_id,
            stop_reason_name(stopped.reason),
        ))
    }));
}

fn stop_reason_name(reason: RequestAutoMergeStopReason) -> &'static str {
    match reason {
        RequestAutoMergeStopReason::RequestChanged => "request_changed",
        RequestAutoMergeStopReason::RequestClosed => "request_closed",
        RequestAutoMergeStopReason::AccessRevoked => "access_revoked",
        RequestAutoMergeStopReason::ChecksFailed => "checks_failed",
        RequestAutoMergeStopReason::ChecksConfigurationError => "checks_configuration_error",
        RequestAutoMergeStopReason::MergeConflict => "merge_conflict",
        RequestAutoMergeStopReason::RequestBranchMissing => "request_branch_missing",
        RequestAutoMergeStopReason::ParentRewritten => "parent_rewritten",
        RequestAutoMergeStopReason::ParentClosed => "parent_closed",
        RequestAutoMergeStopReason::AncestorBlocked => "ancestor_blocked",
        RequestAutoMergeStopReason::NeedsMainUpdate => "needs_main_update",
    }
}
