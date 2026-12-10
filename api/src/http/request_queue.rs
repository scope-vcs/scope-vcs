use super::{
    requests::{RequestListReads, repo_metadata_and_access},
    responses::{
        author_record_response, recorded_actor_response, request_actor_summary_response,
        request_list_item_response, request_list_row_subject,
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
    RequestQueueBootstrapResponse, RequestQueueItemResponse, RequestQueuePageResponse,
};
use scope_domain::repository::access::RepositoryAccessContext;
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

#[derive(Debug, Deserialize)]
pub(crate) struct RequestQueueBootstrapQuery {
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
    let after = query
        .cursor
        .as_deref()
        .map(|cursor| {
            parse_cursor(
                state.cursor_signing_key.as_ref(),
                &repo.record.id,
                query.section,
                cursor,
            )
        })
        .transpose()?;
    let search = parse_queue_search(query.search.as_deref())?;
    let reads = QueueSectionReads {
        state: &state,
        request_views: requested_request_views(&repo, query.view.clone())?,
        repo: &repo,
        viewer_user_id: viewer_user_id.as_deref(),
        search: search.as_ref(),
        now_unix: crate::persistence::unix_now()?,
    };
    let limit = query
        .limit
        .unwrap_or(REQUEST_LIST_DEFAULT_PAGE_SIZE)
        .clamp(1, REQUEST_LIST_MAX_PAGE_SIZE);
    Ok(Json(
        reads.page(query.section, after.as_ref(), limit).await?,
    ))
}

pub(crate) async fn request_queue_bootstrap(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<RequestQueueBootstrapQuery>,
    viewer: Viewer,
) -> Result<Json<RequestQueueBootstrapResponse>, ApiError> {
    let (repo, viewer_user_id) =
        repo_metadata_and_access(&state, &viewer, &owner, &repo_name).await?;
    let search = parse_queue_search(query.search.as_deref())?;
    let reads = QueueSectionReads {
        state: &state,
        request_views: requested_request_views(&repo, query.view.clone())?,
        repo: &repo,
        viewer_user_id: viewer_user_id.as_deref(),
        search: search.as_ref(),
        now_unix: crate::persistence::unix_now()?,
    };
    let (active, unclaimed, set_aside, done) = reads
        .bootstrap_pages(REQUEST_LIST_DEFAULT_PAGE_SIZE)
        .await?;
    Ok(Json(RequestQueueBootstrapResponse {
        active,
        unclaimed,
        set_aside,
        done,
    }))
}

fn parse_queue_search(search: Option<&str>) -> Result<Option<RequestSearch>, ApiError> {
    if search.is_some_and(|search| search.trim().chars().count() > SEARCH_MAX_CHARS) {
        return Err(ApiError::bad_request("request queue search is too long"));
    }
    Ok(search.and_then(RequestSearch::parse))
}

pub(super) struct QueueSectionReads<'a> {
    pub(super) state: &'a AppState,
    pub(super) repo: &'a RepositoryAccessContext,
    pub(super) viewer_user_id: Option<&'a str>,
    pub(super) request_views: Option<Vec<scope_domain::views::ViewId>>,
    pub(super) search: Option<&'a RequestSearch>,
    pub(super) now_unix: u64,
}

impl QueueSectionReads<'_> {
    pub(super) async fn page(
        &self,
        section: RequestQueueSection,
        after: Option<&scope_postgres::db::RequestQueueCursor>,
        limit: usize,
    ) -> Result<RequestQueuePageResponse, ApiError> {
        let page = self
            .state
            .metadata
            .requests()
            .request_queue_page(scope_postgres::db::RequestQueuePageQuery {
                repo_id: &self.repo.record.id,
                section,
                viewer_user_id: self.viewer_user_id,
                access: self.repo.access.clone(),
                views: &self.repo.views,
                request_views: self.request_views.clone(),
                search: self.search,
                after,
                limit: (limit + 1) as u64,
                now_unix: self.now_unix,
            })
            .await?;
        let (rows, next_cursor) = self.paginate_rows(section, page.rows, limit)?;
        let list_rows = rows
            .iter()
            .map(|row| row.request.clone())
            .collect::<Vec<_>>();
        let mut reads =
            RequestListReads::load(self.state, self.repo, self.viewer_user_id, &list_rows).await?;
        self.build_page(
            rows,
            &page.users,
            &mut reads,
            next_cursor,
            page.next_attention_at_unix,
        )
    }

    pub(super) async fn bootstrap_pages(
        &self,
        limit: usize,
    ) -> Result<
        (
            RequestQueuePageResponse,
            RequestQueuePageResponse,
            RequestQueuePageResponse,
            RequestQueuePageResponse,
        ),
        ApiError,
    > {
        let pages = self
            .state
            .metadata
            .requests()
            .request_queue_bootstrap_pages(scope_postgres::db::RequestQueueBootstrapQuery {
                repo_id: &self.repo.record.id,
                viewer_user_id: self.viewer_user_id,
                access: self.repo.access.clone(),
                views: &self.repo.views,
                request_views: self.request_views.clone(),
                search: self.search,
                limit: (limit + 1) as u64,
                now_unix: self.now_unix,
            })
            .await?;
        let (active_rows, active_cursor) =
            self.paginate_rows(RequestQueueSection::Active, pages.active, limit)?;
        let (unclaimed_rows, unclaimed_cursor) =
            self.paginate_rows(RequestQueueSection::Unclaimed, pages.unclaimed, limit)?;
        let (set_aside_rows, set_aside_cursor) =
            self.paginate_rows(RequestQueueSection::SetAside, pages.set_aside, limit)?;
        let (done_rows, done_cursor) =
            self.paginate_rows(RequestQueueSection::Done, pages.done, limit)?;
        let list_rows = active_rows
            .iter()
            .chain(&unclaimed_rows)
            .chain(&set_aside_rows)
            .chain(&done_rows)
            .map(|row| row.request.clone())
            .collect::<Vec<_>>();
        let mut reads =
            RequestListReads::load(self.state, self.repo, self.viewer_user_id, &list_rows).await?;
        Ok((
            self.build_page(
                active_rows,
                &pages.users,
                &mut reads,
                active_cursor,
                pages.next_attention_at_unix,
            )?,
            self.build_page(
                unclaimed_rows,
                &pages.users,
                &mut reads,
                unclaimed_cursor,
                pages.next_attention_at_unix,
            )?,
            self.build_page(
                set_aside_rows,
                &pages.users,
                &mut reads,
                set_aside_cursor,
                pages.next_attention_at_unix,
            )?,
            self.build_page(
                done_rows,
                &pages.users,
                &mut reads,
                done_cursor,
                pages.next_attention_at_unix,
            )?,
        ))
    }

    fn paginate_rows(
        &self,
        section: RequestQueueSection,
        mut rows: Vec<scope_postgres::db::RequestQueueRow>,
        limit: usize,
    ) -> Result<(Vec<scope_postgres::db::RequestQueueRow>, Option<String>), ApiError> {
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = if has_more {
            rows.last()
                .map(|row| {
                    encode_cursor(
                        self.state.cursor_signing_key.as_ref(),
                        &self.repo.record.id,
                        section,
                        &row.cursor,
                    )
                })
                .transpose()?
        } else {
            None
        };
        Ok((rows, next_cursor))
    }

    fn build_page(
        &self,
        rows: Vec<scope_postgres::db::RequestQueueRow>,
        users: &std::collections::BTreeMap<String, scope_domain::account::UserAccount>,
        reads: &mut RequestListReads,
        next_cursor: Option<String>,
        next_attention_at_unix: Option<u64>,
    ) -> Result<RequestQueuePageResponse, ApiError> {
        let repo = self.repo;
        let viewer_user_id = self.viewer_user_id;
        let requests = rows
            .into_iter()
            .map(|row| {
                let author = recorded_actor_response(row.request.author_user_id.as_deref(), users)?;
                let claimer = row
                    .claim
                    .as_ref()
                    .map(|claim| request_actor_summary_response(&claim.claimer_user_id, users))
                    .transpose()?;
                let activity_version = row.request.activity_version;
                let request_id = row.request.id.clone();
                let facts = reads.take_facts(&request_id);
                let viewer = RequestViewer::new(repo.access.clone(), viewer_user_id, false);
                let parent_request_id = match &facts.parent {
                    Some(RequestStackParent::Available { request }) => Some(request.id.clone()),
                    _ => None,
                };
                let next_step = request_queue_next_step(
                    request_list_row_subject(&row.request, reads.mains().view_mains),
                    &viewer,
                    &repo.views,
                    facts.outcomes.checks,
                    facts.outcomes.reviews,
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
                        reads.mains(),
                        repo.record.lifecycle_state,
                        facts,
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
        Ok(RequestQueuePageResponse {
            requests,
            next_cursor,
            next_attention_at_unix,
        })
    }
}

pub(super) fn requested_request_views(
    repo: &scope_domain::repository::access::RepositoryAccessContext,
    view: Option<scope_api_contract::ViewId>,
) -> Result<Option<Vec<scope_domain::views::ViewId>>, ApiError> {
    match view.map(scope_domain::views::ViewId::from) {
        Some(view) if repo.can_read_view(&view) => Ok(Some(
            repo.views
                .readable_views(Some(&view))
                .into_iter()
                .cloned()
                .collect(),
        )),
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
    let viewer = Viewer::signed_in(user.clone());
    let (repo, _) = repo_metadata_and_access(&state, &viewer, &owner, &repo_name).await?;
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
    let snapshot =
        super::request_state::load(&state, &viewer, &owner, &repo_name, &request_id).await?;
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
    let aad = cursor_aad(repo_id, section);
    let ciphertext = ChaCha20Poly1305::new(&cursor_key(signing_key).into())
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad.as_bytes(),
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
    let aad = cursor_aad(repo_id, section);
    let plaintext = ChaCha20Poly1305::new(&cursor_key(signing_key).into())
        .decrypt(
            &Nonce::try_from(nonce).map_err(|_| invalid())?,
            Payload {
                msg: ciphertext,
                aad: aad.as_bytes(),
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
