use super::{
    requests::{current_main_oid_for_context, repo_metadata_and_access},
    responses::{
        RequestGateOutcomes, RequestListItemFacts, RequestMains, author_record_response,
        recorded_actor_response, request_actor_summary_response, request_list_item_response,
        request_list_row_subject,
    },
};
use crate::after_commit::AfterCommit;
use crate::auth::{scope::require_scope_user, viewer::Viewer};
use crate::repo_events::RepoChangeReason;
use crate::{error::ApiError, state::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use scope_api_contract::{
    RequestAttentionActionRequest, RequestAttentionMutationResponse, RequestAttentionResponse,
    RequestQueueItemResponse, RequestQueuePageResponse,
};
use scope_domain::requests::{
    REQUEST_LIST_DEFAULT_PAGE_SIZE, REQUEST_LIST_MAX_PAGE_SIZE, RequestQueueClassification,
    RequestQueueGroup, RequestQueueSection, RequestQueueStackMember, RequestSearch,
    RequestStackParent, RequestViewer, request_queue_group, request_queue_next_step,
    request_queue_stack_groups,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const CURSOR_PREFIX: &str = "scope_rq_";
const CURSOR_NONCE_BYTES: usize = 12;
const CURSOR_MAX_ENCODED_BYTES: usize = 2_048;
const CURSOR_KEY_DOMAIN: &[u8] = b"scope.request-queue-cursor.key.v2\0";
const CURSOR_AAD_DOMAIN: &str = "scope.request-queue-cursor.aad.v2";
pub(super) const SEARCH_MAX_CHARS: usize = 200;

#[derive(Debug, Deserialize)]
pub(crate) struct RequestQueueQuery {
    section: RequestQueueSection,
    cursor: Option<String>,
    limit: Option<usize>,
    search: Option<String>,
    view: Option<scope_api_contract::ViewId>,
}

pub(crate) async fn request_queue(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<RequestQueueQuery>,
    viewer: Viewer,
) -> Result<Json<RequestQueuePageResponse>, ApiError> {
    let (repo, viewer_user_id) =
        repo_metadata_and_access(&state, &viewer, &owner, &repo_name).await?;
    let request_views = requested_request_views(&repo, query.view.clone())?;
    let after = query
        .cursor
        .as_deref()
        .map(|cursor| {
            parse_cursor(
                state.push_intent_signing_key.as_ref(),
                &repo.record.id,
                query.section,
                cursor,
            )
        })
        .transpose()?;
    if query
        .search
        .as_deref()
        .is_some_and(|search| search.trim().chars().count() > SEARCH_MAX_CHARS)
    {
        return Err(ApiError::bad_request("request queue search is too long"));
    }
    let search = query.search.as_deref().and_then(RequestSearch::parse);
    let limit = query
        .limit
        .unwrap_or(REQUEST_LIST_DEFAULT_PAGE_SIZE)
        .clamp(1, REQUEST_LIST_MAX_PAGE_SIZE);
    let now_unix = crate::persistence::unix_now()?;
    let mut page = state
        .metadata
        .requests()
        .request_queue_page(scope_postgres::db::RequestQueuePageQuery {
            repo_id: &repo.record.id,
            section: query.section,
            viewer_user_id: viewer_user_id.as_deref(),
            access: repo.access.clone(),
            views: &repo.views,
            request_views,
            search: search.as_ref(),
            after: after.as_ref(),
            limit: (limit + 1) as u64,
            now_unix,
        })
        .await?;
    let has_more = page.rows.len() > limit;
    page.rows.truncate(limit);
    let next_cursor = if has_more {
        page.rows
            .last()
            .map(|row| {
                encode_cursor(
                    state.push_intent_signing_key.as_ref(),
                    &repo.record.id,
                    query.section,
                    &row.cursor,
                )
            })
            .transpose()?
    } else {
        None
    };
    let current_main_oid = if page.rows.is_empty() {
        None
    } else {
        current_main_oid_for_context(&state, &repo).await?
    };
    let view_mains = state
        .metadata
        .requests()
        .request_view_mains(&repo.record.id)
        .await?;
    let rows = page
        .rows
        .iter()
        .map(|row| row.request.clone())
        .collect::<Vec<_>>();
    let heads = rows
        .iter()
        .filter_map(crate::use_cases::request_checks::GatedHead::of_row)
        .collect::<Vec<_>>();
    let checks =
        crate::use_cases::request_checks::checks_outcomes(&state, &repo.record.id, &heads).await?;
    let reviews = crate::use_cases::github::review_bot_statuses::reviews_outcomes(
        &state,
        &repo.record.id,
        &repo.views,
        &heads,
    )
    .await?;
    let mut parents = state
        .metadata
        .requests()
        .request_stack_parents(&repo, viewer_user_id.as_deref(), &rows)
        .await?;
    let mut diff_stats = crate::use_cases::request_diff_stats::readable_request_diff_stats(
        &state,
        &repo,
        &rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>(),
    )
    .await?;
    let requests = page
        .rows
        .into_iter()
        .map(|row| {
            let author =
                recorded_actor_response(row.request.author_user_id.as_deref(), &page.users)?;
            let claimer = row
                .claim
                .as_ref()
                .map(|claim| request_actor_summary_response(&claim.claimer_user_id, &page.users))
                .transpose()?;
            let activity_version = row.request.activity_version;
            let request_id = row.request.id.clone();
            let checks = checks
                .get(&request_id)
                .copied()
                .unwrap_or(scope_domain::requests::RequestChecksOutcome::NotEvaluated);
            let reviews = reviews
                .get(&request_id)
                .copied()
                .unwrap_or(scope_domain::requests::RequestReviewsOutcome::Clear);
            let viewer = RequestViewer::new(repo.access.clone(), viewer_user_id.as_deref(), false);
            let parent_request_id = match parents.get(&request_id) {
                Some(RequestStackParent::Available { request }) => Some(request.id.clone()),
                _ => None,
            };
            let next_step = request_queue_next_step(
                request_list_row_subject(&row.request, &view_mains),
                &viewer,
                &repo.views,
                checks,
                reviews,
                repo.record.lifecycle_state,
                row.attention.reason,
            );
            let group = request_queue_group(
                row.attention.section,
                row.attention.reason,
                next_step,
                repo.access.is_maintainer(),
            );
            let item = RequestQueueItemResponse {
                attention_at_unix: row.cursor.updated_at_unix,
                request: request_list_item_response(
                    row.request,
                    &viewer,
                    &repo.views,
                    RequestMains {
                        viewer_main_oid: current_main_oid.as_deref(),
                        view_mains: &view_mains,
                    },
                    repo.record.lifecycle_state,
                    RequestListItemFacts {
                        outcomes: RequestGateOutcomes { checks, reviews },
                        parent: parents.remove(&request_id),
                        diff_stat: diff_stats.remove(&request_id),
                    },
                )?,
                author,
                author_record: row.author_record.map(author_record_response),
                attention: attention_response(row.attention, activity_version, group),
                claimer,
                next_step: next_step.into(),
            };
            Ok((item, group, parent_request_id))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let stack_groups = request_queue_stack_groups(
        &requests
            .iter()
            .map(|(item, group, parent_request_id)| RequestQueueStackMember {
                request_id: &item.request.id,
                parent_request_id: parent_request_id.as_deref(),
                group: *group,
            })
            .collect::<Vec<_>>(),
    );
    let requests = requests
        .into_iter()
        .zip(stack_groups)
        .map(|((mut item, _, _), stack_group)| {
            item.attention.stack_group = stack_group.into();
            item
        })
        .collect();
    Ok(Json(RequestQueuePageResponse {
        requests,
        next_cursor,
        next_attention_at_unix: page.next_attention_at_unix,
    }))
}

pub(super) fn requested_request_views(
    repo: &scope_domain::repository::access::RepositoryAccessContext,
    view: Option<scope_api_contract::ViewId>,
) -> Result<Option<Vec<scope_domain::views::ViewId>>, ApiError> {
    match view.map(scope_domain::views::ViewId::from) {
        Some(view) if repo.can_read_view(&view) => {
            Ok(Some(repo.views.labels(&view).into_iter().collect()))
        }
        Some(_) => Err(ApiError::forbidden("view access required")),
        None => Ok(None),
    }
}

pub(crate) async fn apply_attention(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name, request_id)): Path<(String, String, String)>,
    Json(input): Json<RequestAttentionActionRequest>,
) -> Result<Json<RequestAttentionMutationResponse>, ApiError> {
    let user = require_scope_user(&state, &headers).await?;
    let (repo, _) = repo_metadata_and_access(
        &state,
        &Viewer::resolve(&state, &headers).await?,
        &owner,
        &repo_name,
    )
    .await?;
    let (action, expected_activity_version) = match input {
        RequestAttentionActionRequest::Claim {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Claim,
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Wait {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Wait,
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Settle {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Settle,
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Snooze {
            expected_activity_version,
            until_unix,
        } => (
            scope_domain::requests::RequestAttentionAction::Snooze { until_unix },
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Restore {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Restore,
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Release {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Release,
            expected_activity_version,
        ),
        RequestAttentionActionRequest::Acknowledge {
            expected_activity_version,
        } => (
            scope_domain::requests::RequestAttentionAction::Acknowledge,
            expected_activity_version,
        ),
    };
    let result = state
        .metadata
        .requests()
        .apply_request_attention(scope_postgres::db::ApplyRequestAttentionCommand {
            repo_id: repo.record.id.clone(),
            request_id: request_id.clone(),
            actor_user_id: user.id,
            expected_activity_version,
            action,
            now_unix: crate::persistence::unix_now()?,
        })
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &repo.incarnation(),
        RepoChangeReason::RequestAttentionChanged,
    )]);
    let claimer = if let Some(claim) = &result.claim {
        let users = state
            .metadata
            .auth()
            .users_by_ids([claim.claimer_user_id.clone()])
            .await?;
        Some(request_actor_summary_response(
            &claim.claimer_user_id,
            &users,
        )?)
    } else {
        None
    };
    let snapshot = super::request_state::load(
        &state,
        &Viewer::resolve(&state, &headers).await?,
        &owner,
        &repo_name,
        &request_id,
    )
    .await?;
    let checks = snapshot.checks_outcome();
    let next_step = request_queue_next_step(
        scope_domain::requests::RequestMergeSubject::new(&snapshot.request, &snapshot.view_mains),
        &super::request_state::viewer(&snapshot),
        &snapshot.repository.views,
        checks,
        snapshot.reviews_outcome(),
        snapshot.repository.record.lifecycle_state,
        result.attention.reason,
    );
    let group = request_queue_group(
        result.attention.section,
        result.attention.reason,
        next_step,
        repo.access.is_maintainer(),
    );
    Ok(Json(RequestAttentionMutationResponse {
        attention: attention_response(result.attention, result.activity_version, group),
        claimer,
        next_step: next_step.into(),
    }))
}

pub(crate) fn attention_response(
    value: RequestQueueClassification,
    activity_version: u64,
    group: RequestQueueGroup,
) -> RequestAttentionResponse {
    RequestAttentionResponse {
        group: group.into(),
        stack_group: group.into(),
        state: value.state.into(),
        reason: value.reason.into(),
        activity_version,
        through_activity_version: value.through_activity_version,
        snoozed_until_unix: value.snoozed_until_unix,
        revision: value.revision,
        can_claim: value.can_claim,
        can_set_aside: value.can_set_aside,
        can_restore: value.can_restore,
        can_release: value.can_release,
    }
}

fn encode_cursor(
    signing_key: &[u8],
    repo_id: &str,
    section: RequestQueueSection,
    cursor: &scope_postgres::db::RequestQueueCursor,
) -> Result<String, ApiError> {
    let plaintext = format!("{}:{}", cursor.updated_at_unix, cursor.request_id);
    let mut nonce = [0_u8; CURSOR_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|error| {
        ApiError::internal_message(format!("queue cursor nonce failed: {error}"))
    })?;
    let ciphertext = ChaCha20Poly1305::new(&cursor_key(signing_key).into())
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext.as_bytes(),
                aad: cursor_aad(repo_id, section).as_bytes(),
            },
        )
        .map_err(|_| ApiError::internal_message("queue cursor encryption failed"))?;
    let mut envelope = Vec::with_capacity(nonce.len() + ciphertext.len());
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&ciphertext);
    Ok(format!(
        "{CURSOR_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(envelope)
    ))
}

fn parse_cursor(
    signing_key: &[u8],
    repo_id: &str,
    section: RequestQueueSection,
    value: &str,
) -> Result<scope_postgres::db::RequestQueueCursor, ApiError> {
    let invalid = || ApiError::bad_request("invalid request queue cursor");
    let encoded = value
        .strip_prefix(CURSOR_PREFIX)
        .filter(|encoded| encoded.len() <= CURSOR_MAX_ENCODED_BYTES)
        .ok_or_else(invalid)?;
    let envelope = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid())?;
    if envelope.len() <= CURSOR_NONCE_BYTES {
        return Err(invalid());
    }
    let (nonce, ciphertext) = envelope.split_at(CURSOR_NONCE_BYTES);
    let plaintext = ChaCha20Poly1305::new(&cursor_key(signing_key).into())
        .decrypt(
            &Nonce::try_from(nonce).map_err(|_| invalid())?,
            Payload {
                msg: ciphertext,
                aad: cursor_aad(repo_id, section).as_bytes(),
            },
        )
        .map_err(|_| invalid())?;
    let plaintext = std::str::from_utf8(&plaintext).map_err(|_| invalid())?;
    let (updated, request_id) = plaintext.split_once(':').ok_or_else(invalid)?;
    let updated_at_unix = updated.parse::<u64>().map_err(|_| invalid())?;
    i64::try_from(updated_at_unix).map_err(|_| invalid())?;
    if request_id.is_empty() || request_id.contains(':') {
        return Err(invalid());
    }
    Ok(scope_postgres::db::RequestQueueCursor {
        updated_at_unix,
        request_id: request_id.to_string(),
    })
}

fn cursor_key(signing_key: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CURSOR_KEY_DOMAIN);
    digest.update(signing_key);
    digest.finalize().into()
}

fn cursor_aad(repo_id: &str, section: RequestQueueSection) -> String {
    let section = section.as_str();
    format!("{CURSOR_AAD_DOMAIN}\0{repo_id}\0{section}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_cursor_is_confidential_and_bound_to_section() {
        let cursor = scope_postgres::db::RequestQueueCursor {
            updated_at_unix: 12,
            request_id: "request".into(),
        };
        let encoded = encode_cursor(b"key", "repo", RequestQueueSection::Active, &cursor).unwrap();
        assert!(!encoded.contains("request"));
        assert_eq!(
            parse_cursor(b"key", "repo", RequestQueueSection::Active, &encoded).unwrap(),
            cursor
        );
        assert!(parse_cursor(b"key", "repo", RequestQueueSection::SetAside, &encoded).is_err());
        let out_of_range = scope_postgres::db::RequestQueueCursor {
            updated_at_unix: i64::MAX as u64 + 1,
            request_id: "request".into(),
        };
        let encoded =
            encode_cursor(b"key", "repo", RequestQueueSection::Active, &out_of_range).unwrap();
        assert!(parse_cursor(b"key", "repo", RequestQueueSection::Active, &encoded).is_err());
    }
}
