use crate::after_commit::AfterCommit;
use crate::{
    auth::{
        scope::{caller_event_source, require_scope_user},
        viewer::Viewer,
    },
    error::ApiError,
    git::request_refs::{
        create_request_receive_pack_staging_repo, request_revision_git_facts,
        with_request_revision_store_repo,
    },
    operation_analytics::request_stack_depth,
    persistence::unix_now,
    persistence_ids::generate_prefixed_id,
    state::AppState,
    use_cases::request_base_publication::{
        RequestBasePublicationHeaders, prepare_request_base_publication,
        request_stack_child_publication_facts, restore_request_main,
    },
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_api_contract::{RequestRevisionContextRequest, RequestRevisionContextResponse};
use scope_domain::requests::{RecordRequestRevisionInput, RequestBase};
use scope_postgres::db::RequestBasePublicationFacts;
use scope_postgres::db::RequestRevisionContextPublication;
use scope_product_analytics::{ProductEvent, RequestRevisionKind};

pub(crate) async fn publish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<RequestRevisionContextRequest>,
) -> Result<Json<RequestRevisionContextResponse>, ApiError> {
    let actor = require_scope_user(&state, &headers).await?;
    let base: RequestBase = input.base.into();
    let context = RequestRevisionContextPublication {
        operation_key: input.operation_key,
        expected_revision_id: input.expected_revision_id,
        expected_head_oid: input.expected_head_oid.as_str().to_string(),
        expected_base_version: input.expected_base_version,
        base: base.clone(),
        expected_parent_base_version: input.expected_parent_base_version,
    };
    let snapshot = super::request_state::load(
        &state,
        &Viewer::resolve(&state, &headers).await?,
        &owner,
        &repo_name,
        &request_id,
    )
    .await?;
    let request = &snapshot.request;
    let change = request.change()?;
    let incarnation = snapshot.repository.incarnation();
    let event_id = generate_prefixed_id("event_request_revision_context")?;
    let mutation = if let Some(receipt) = state
        .metadata
        .requests()
        .request_revision_context_receipt(&request_id, &actor.id, &context)
        .await?
    {
        receipt
    } else {
        let revision = snapshot
            .revision
            .as_ref()
            .ok_or_else(|| ApiError::conflict("request has no saved revision"))?;
        let staging_state = state.clone();
        let staging_incarnation = incarnation.clone();
        let staging = with_request_revision_store_repo(
            &state,
            &incarnation,
            request,
            revision,
            move |raw_repo, _| {
                create_request_receive_pack_staging_repo(
                    &staging_state,
                    &staging_incarnation,
                    raw_repo,
                )
            },
        )
        .await?;
        let publication = async {
            let publication_headers = RequestBasePublicationHeaders {
                base: base.clone(),
                expected_base_version: context.expected_base_version,
                expected_parent_base_version: context.expected_parent_base_version,
            };
            let parent = prepare_request_base_publication(
                &state,
                &incarnation,
                request,
                Some(&publication_headers),
                &staging,
                &change.head_oid,
                snapshot.repository.record.change_version,
            )
            .await?;
            let main = match &parent {
                RequestBasePublicationFacts::Main { main_head_oid, .. } => main_head_oid.clone(),
                RequestBasePublicationFacts::Unchanged { .. }
                | RequestBasePublicationFacts::Request(_) => {
                    restore_request_main(&state, &incarnation, &request.view, &staging).await?
                }
            };
            if &request.view != snapshot.repository.views.full() {
                let git =
                    crate::git::repository_git::RepositoryGit::load(&state, &incarnation).await?;
                let push_context = state
                    .metadata
                    .repositories()
                    .git_push_state(&owner, &repo_name, &actor.id)
                    .await?
                    .ok_or_else(|| ApiError::not_found("repo not found"))?;
                let repo_config = push_context.repo_config;
                crate::git::request_ref_view_safety::ensure_request_ref_is_view_safe(
                    crate::git::request_ref_view_safety::RequestView::new(
                        &git,
                        &snapshot.repository.views,
                        &request.view,
                    ),
                    &repo_config,
                    &state,
                    &staging,
                    &change.head_oid,
                )
                .await?;
            }
            let path = staging.clone();
            let old_main = change.main_ancestor_oid.clone();
            let head = change.head_oid.clone();
            let git_facts = crate::git::blocking::run(move || {
                request_revision_git_facts(&path, &old_main, &head, &head, Some(&main))
            })
            .await?;
            let children = request_stack_child_publication_facts(
                &state,
                &incarnation,
                request,
                &staging,
                &change.head_oid,
            )
            .await?;
            state
                .metadata
                .requests()
                .record_request_revision_context(
                    RecordRequestRevisionInput {
                        request_id: request.id.clone(),
                        actor_user_id: actor.id.clone(),
                        expected_old_head_oid: Some(context.expected_head_oid.clone()),
                        new_head_oid: context.expected_head_oid.clone(),
                        new_base: Some(base),
                        new_base_stack_depth: None,

                        git_facts,
                        event_id: event_id.clone(),
                        body: None,
                        now_unix: unix_now()?,
                    },
                    context,
                    Some(parent),
                    children,
                )
                .await
                .map_err(ApiError::from)
        }
        .await;
        crate::git::storage::discard_dir(&staging);
        publication?
    };
    if mutation.event.id == event_id {
        state.after_commit([AfterCommit::Analytics(ProductEvent::request_revised(
            &actor.id,
            incarnation.incarnation_id(),
            &request.id,
            request.view.clone(),
            caller_event_source(&headers),
            RequestRevisionKind::ContextReparent,
            request_stack_depth(&mutation.request),
        ))]);
    }
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(
        &state,
        mutation.stopped_auto_merges.iter().cloned(),
    );
    state.after_commit([AfterCommit::request_summary(
        &incarnation,
        crate::repo_events::RepoChangeReason::RequestRevised,
    )]);
    crate::use_cases::request_diff_stats::record_published_revision_diff_stat(
        &state,
        &incarnation,
        &mutation.request,
        &mutation.revision,
        None,
    )
    .await;
    if let Err(error) = crate::use_cases::request_checks::checks_view(
        &state,
        &snapshot.repository.record,
        &mutation.request,
    )
    .await
    {
        tracing::warn!(request_id = %request_id, error = %error.operator_diagnostic(), "request context accepted; check evaluation deferred");
    }
    let accepted = super::request_state::load(
        &state,
        &Viewer::resolve(&state, &headers).await?,
        &owner,
        &repo_name,
        &request_id,
    )
    .await?;
    Ok(Json(RequestRevisionContextResponse {
        request: super::request_state::summary_response(
            &accepted,
            super::request_state::viewer(&accepted),
        )?,
        revision_id: mutation.revision.id,
    }))
}
