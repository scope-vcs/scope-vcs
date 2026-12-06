use super::{
    access::{NativeRepo, NativeWriter},
    objects::{self, Uploads},
    paths::{self, MAX_OPS},
    storage,
};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_postgres::db::{NativeCommit, NativeUploadTicket, NativeZoneCommit};
use scope_vcs::{
    ApplyMode, ApplyRequest, ApplyResponse, ChangeId, ObjectId, PrepareRequest, PrepareResponse,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

const TICKET_TTL_SECONDS: i64 = 15 * 60;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_REQUEST_ID_BYTES: usize = 128;

pub(super) fn unix_now() -> Result<i64, ApiError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .ok_or_else(|| ApiError::internal_message("system clock is before the Unix epoch"))
}

pub(super) fn random_change_id() -> Result<ChangeId, ApiError> {
    ChangeId::random().map_err(|error| {
        ApiError::internal_message(format!("change id generation failed: {error}"))
    })
}

pub(super) fn validate_message(message: &str) -> Result<(), ApiError> {
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err(ApiError::bad_request(format!(
            "a change message must be between 1 and {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn validate_request_id(request_id: &str) -> Result<(), ApiError> {
    let valid = !request_id.is_empty()
        && request_id.len() <= MAX_REQUEST_ID_BYTES
        && request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(ApiError::bad_request("request id is malformed"))
    }
}

pub(super) async fn current_frontier(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<BTreeMap<ZoneId, u64>, ApiError> {
    Ok(state
        .metadata
        .native_vcs()
        .zone_frontiers(&repo.repo_id, &repo.zones)
        .await?
        .into_iter()
        .map(|(zone, frontier)| (zone, frontier.head_seq))
        .collect())
}

pub(super) async fn prepare(
    state: &AppState,
    writer: NativeWriter,
    request: PrepareRequest,
) -> Result<PrepareResponse, ApiError> {
    let repo = &writer.repo;
    let zone_ops = paths::zone_ops(&repo.repo_config, &repo.view, &request.ops)?;
    if request.candidate_objects.len() > MAX_OPS {
        return Err(ApiError::payload_too_large(format!(
            "a change can name at most {MAX_OPS} candidate objects"
        )));
    }
    let store = state.metadata.native_vcs();
    let touched = zone_ops.keys().cloned().collect::<Vec<_>>();
    let frontiers = store.zone_frontiers(&repo.repo_id, &touched).await?;
    let mut expected_zone_seqs = BTreeMap::new();
    for zone in touched {
        let head = frontiers.get(&zone).map_or(0, |frontier| frontier.head_seq);
        if let Some(claimed) = request.expected_zone_seqs.get(&zone)
            && *claimed != head
        {
            return Err(ApiError::conflict(format!(
                "zone {zone} is at sequence {head}, not {claimed}; sync and retry"
            )));
        }
        expected_zone_seqs.insert(zone, head);
    }
    let references = objects::referenced(&zone_ops);
    let referenced_ids = references
        .values()
        .flat_map(|ids| ids.keys().copied())
        .collect::<BTreeSet<_>>();
    let candidates = request
        .candidate_objects
        .iter()
        .map(|candidate| candidate.object_id)
        .collect::<BTreeSet<_>>();
    let ids = referenced_ids
        .union(&candidates)
        .copied()
        .collect::<Vec<ObjectId>>();
    let present = store
        .published_objects_in(&repo.repo_id, &repo.zones, &ids)
        .await?;
    let mut missing = BTreeSet::new();
    for (zone, ids) in &references {
        missing.extend(
            ids.keys()
                .filter(|id| !present.contains(&(zone.clone(), **id)))
                .copied(),
        );
    }
    missing.extend(
        candidates
            .difference(&referenced_ids)
            .filter(|id| !present.iter().any(|(_, present_id)| present_id == *id)),
    );
    let now = unix_now()?;
    let ticket = NativeUploadTicket {
        ticket_id: format!("vcs_ticket_{}", random_change_id()?.to_hex()),
        repo_id: repo.repo_id.clone(),
        view: repo.view.clone(),
        author_id: writer.author_id.clone(),
        base_change_id: request.base_change_id,
        expected_zone_seqs,
        missing_objects: missing.into_iter().collect(),
        expires_at_unix: now + TICKET_TTL_SECONDS,
    };
    store.insert_upload_ticket(&ticket, now).await?;
    Ok(PrepareResponse {
        ticket_id: ticket.ticket_id,
        missing_object_ids: ticket.missing_objects,
        expires_at_unix: ticket.expires_at_unix,
    })
}

pub(super) async fn apply(
    state: &AppState,
    writer: NativeWriter,
    request: ApplyRequest,
) -> Result<ApplyResponse, ApiError> {
    let repo = &writer.repo;
    validate_message(&request.message)?;
    let zone_ops = paths::zone_ops(&repo.repo_config, &repo.view, &request.ops)?;
    let uploads = Uploads::verify(request.uploaded_objects)?;
    let store = state.metadata.native_vcs();
    let ticket = store
        .upload_ticket(&request.ticket_id)
        .await?
        .filter(|ticket| {
            ticket.repo_id == repo.repo_id
                && ticket.view == repo.view
                && ticket.author_id == writer.author_id
        })
        .ok_or_else(|| ApiError::not_found("upload ticket not found"))?;
    if ticket.expires_at_unix < unix_now()? {
        return Err(ApiError::conflict("upload ticket expired; prepare again"));
    }
    let to_store = objects::verify_possession(state, &repo.repo_id, &zone_ops, &uploads).await?;
    let change_id = random_change_id()?;
    let (stored_inline, merged_paths) = match request.mode {
        ApplyMode::Main => {
            let mut zones = Vec::with_capacity(zone_ops.len());
            let mut next_seqs = BTreeMap::new();
            for (zone, ops) in zone_ops {
                let expected_head = *ticket.expected_zone_seqs.get(&zone).ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "zone {zone} was not part of the prepared change"
                    ))
                })?;
                next_seqs.insert(zone.clone(), expected_head + 1);
                zones.push(NativeZoneCommit {
                    zone,
                    expected_head,
                    ops,
                });
            }
            let merged_paths = zones.iter().map(|zone| zone.ops.len()).sum();
            let occurred_at_unix = unix_now()?;
            let staged = storage::stage(state, &repo.repo_id, to_store, &next_seqs).await?;
            let slabs = staged.slabs.clone();
            let committed = store
                .commit(NativeCommit {
                    repo_id: repo.repo_id.clone(),
                    change_id,
                    parent_change_id: ticket.base_change_id,
                    author_id: writer.author_id.clone(),
                    message: request.message,
                    occurred_at_unix,
                    zones,
                    slabs: staged.slabs,
                    objects: staged.objects,
                    consume_ticket: Some(ticket.ticket_id),
                })
                .await;
            if let Err(error) = committed {
                storage::discard_unless_ambiguous(state, &slabs, &error).await;
                return Err(error.into());
            }
            (staged.inline, merged_paths)
        }
        ApplyMode::Request { request_id } => {
            validate_request_id(&request_id)?;
            let staged = storage::stage(state, &repo.repo_id, to_store, &BTreeMap::new()).await?;
            let stored = store
                .store_draft_objects(
                    &repo.repo_id,
                    &staged.slabs,
                    &staged.objects,
                    Some(&ticket.ticket_id),
                )
                .await;
            if let Err(error) = stored {
                storage::discard_unless_ambiguous(state, &staged.slabs, &error).await;
                return Err(error.into());
            }
            (staged.inline, 0)
        }
    };
    Ok(ApplyResponse {
        change_id,
        frontier: current_frontier(state, repo).await?,
        stored_inline,
        merged_paths,
        conflicts: Vec::new(),
    })
}
