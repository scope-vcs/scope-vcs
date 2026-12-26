use super::{
    access::NativeRepo,
    manifest_pages,
    rebuild::{REBUILD_AUTHOR, ensure_current_policy, read_unchanged},
    storage,
};
use crate::{error::ApiError, state::AppState};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use scope_domain::github::main_sync::github_change_author_label;
use scope_domain::views::ZoneId;
use scope_postgres::db::{
    NativeChange, NativeCheckoutSnapshot, NativeDeltaPageLimit, NativeDeltaSource,
    NativeObjectLocation, NativeSlabRecord, NativeZoneFrontier, NativeZoneHead,
};
use scope_vcs::{
    ChangeId, DeltaOp, MAIN_REF, NATIVE_PROTOCOL_VERSION, ObjectId, ObjectsRequest, OpenRequest,
    OpenResponse, PublishedSlabDescriptor, SyncRequest, SyncResponse, WireObject, ZoneDelta,
    ZoneFrontierSummary,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_WANTED_OBJECTS: usize = 4096;
const MAX_FETCH_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct SyncLimits {
    pub(crate) max_deltas: usize,
    pub(crate) max_ops: usize,
    pub(crate) max_bytes: usize,
    pub(crate) max_inline_bytes: u64,
}

const DEFAULT_SYNC_LIMITS: SyncLimits = SyncLimits {
    max_deltas: 256,
    max_ops: 8_192,
    max_bytes: 8 * 1024 * 1024,
    max_inline_bytes: 16 * 1024 * 1024,
};

pub(super) fn ensure_after_floor(
    zone: &ZoneId,
    seq: u64,
    head: &NativeZoneHead,
) -> Result<(), ApiError> {
    let floor = head.history_floor_seq;
    if floor > 0 && seq <= floor {
        return Err(ApiError::conflict(format!(
            "zone {zone} history through sequence {floor} was rebuilt or pruned; clone again with scope clone --native"
        )));
    }
    Ok(())
}

pub(super) fn claimed_seq(claimed: &BTreeMap<ZoneId, u64>, zone: &ZoneId, head_seq: u64) -> u64 {
    let unlisted = if claimed.is_empty() { head_seq } else { 0 };
    claimed.get(zone).copied().unwrap_or(unlisted)
}

pub(super) fn ensure_main(ref_name: &str) -> Result<(), ApiError> {
    if ref_name == MAIN_REF {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "native VCS serves only the {MAIN_REF} ref"
        )))
    }
}

fn descriptor(slab: NativeSlabRecord) -> PublishedSlabDescriptor {
    PublishedSlabDescriptor {
        zone: slab.zone,
        slab_id: slab.slab_id,
        min_seq: slab.min_seq,
        max_seq: slab.max_seq,
        compressed_bytes: slab.compressed_bytes,
    }
}

fn visible_manifest(
    repo: &NativeRepo,
    frontier: &NativeZoneFrontier,
) -> Result<Option<(ObjectId, Vec<u8>)>, ApiError> {
    let Some(bytes) = frontier.manifest.as_ref() else {
        return Ok(None);
    };
    manifest_pages::visible_bytes(
        repo.repo_config.views(),
        &repo.view,
        &frontier.zone,
        bytes.clone(),
    )
    .map(Some)
}

async fn checkout_snapshot(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<NativeCheckoutSnapshot, ApiError> {
    ensure_current_policy(state, repo).await?;
    let snapshot = state
        .metadata
        .native_vcs()
        .checkout_snapshot(
            &repo.repo_id,
            &repo.incarnation_id,
            &repo.policy_digest,
            &repo.zones,
        )
        .await?;
    #[cfg(test)]
    if let Ok(Some(push)) = super::AFTER_CHECKOUT_SNAPSHOT.try_with(std::cell::Cell::take) {
        push.await;
    }
    Ok(snapshot)
}

fn snapshot_id(repo: &NativeRepo, snapshot: &NativeCheckoutSnapshot) -> Result<String, ApiError> {
    let heads = snapshot
        .heads
        .iter()
        .map(|(zone, head)| (zone, head.head_seq))
        .collect::<Vec<_>>();
    let identity = serde_json::to_vec(&(
        &repo.repo_id,
        &repo.incarnation_id,
        &repo.view,
        &repo.policy_digest,
        heads,
        snapshot.change_id,
    ))
    .map_err(ApiError::internal)?;
    Ok(hex::encode(Sha256::digest(identity)))
}

pub(super) async fn open(
    state: &AppState,
    repo: NativeRepo,
    request: OpenRequest,
) -> Result<OpenResponse, ApiError> {
    ensure_main(&request.ref_name)?;
    if request.manifest_cursor.is_some() && request.max_manifest_entries.is_none() {
        return Err(ApiError::bad_request(
            "a native manifest cursor requires max_manifest_entries",
        ));
    }
    let snapshot = checkout_snapshot(state, &repo).await?;
    let page = match request.max_manifest_entries {
        Some(max_entries) => {
            manifest_pages::page(
                &snapshot,
                &snapshot_id(&repo, &snapshot)?,
                &repo,
                request.manifest_cursor.as_deref(),
                max_entries,
            )
            .await?
        }
        None => inline_manifests(&snapshot, &repo).await?,
    };
    let change_id = snapshot.change_id;
    snapshot.finish().await?;
    let store = state.metadata.native_vcs();
    let published_slabs = if request.include_history && request.manifest_cursor.is_none() {
        store
            .published_slabs(&repo.repo_id, &repo.incarnation_id, &repo.zones, None)
            .await?
            .into_iter()
            .map(descriptor)
            .collect()
    } else {
        Vec::new()
    };
    Ok(OpenResponse {
        protocol_version: NATIVE_PROTOCOL_VERSION,
        change_id,
        policy_digest: Some(repo.policy_digest),
        repo_id: repo.repo_id,
        incarnation_id: Some(repo.incarnation_id),
        view: repo.view,
        zones: page.zones,
        inline_manifests: page.inline,
        published_slabs,
        manifest_chunks: page.chunks,
        next_manifest_cursor: page.next_cursor,
    })
}

async fn inline_manifests(
    snapshot: &NativeCheckoutSnapshot,
    repo: &NativeRepo,
) -> Result<manifest_pages::ManifestPage, ApiError> {
    let frontiers = snapshot.frontiers().await?;
    let mut page = manifest_pages::ManifestPage::default();
    for frontier in frontiers.values() {
        let manifest = visible_manifest(repo, frontier)?;
        page.zones.push(ZoneFrontierSummary {
            zone: frontier.zone.clone(),
            head_seq: frontier.head_seq,
            manifest_id: manifest.as_ref().map(|(id, _)| *id),
        });
        if let Some((_, bytes)) = manifest {
            page.inline.insert(frontier.zone.clone(), bytes);
        }
    }
    Ok(page)
}

pub(super) async fn sync(
    state: &AppState,
    repo: NativeRepo,
    request: SyncRequest,
) -> Result<SyncResponse, ApiError> {
    let limits = DEFAULT_SYNC_LIMITS;
    #[cfg(test)]
    let limits = SyncLimits {
        max_deltas: super::SYNC_PAGE_SIZE
            .try_with(|limit| *limit)
            .unwrap_or(limits.max_deltas),
        ..limits
    };
    sync_with_limits(state, repo, request, limits).await
}

pub(super) async fn sync_with_limits(
    state: &AppState,
    repo: NativeRepo,
    request: SyncRequest,
    limits: SyncLimits,
) -> Result<SyncResponse, ApiError> {
    ensure_main(&request.ref_name)?;
    let mut snapshot = checkout_snapshot(state, &repo).await?;
    let identity = pin(state, &repo, &mut snapshot, request.snapshot_id.as_deref())?;
    let mut response = SyncResponse {
        incarnation_id: Some(repo.incarnation_id.clone()),
        policy_digest: Some(repo.policy_digest.clone()),
        snapshot_id: Some(identity),
        refresh_required: needs_snapshot_refresh(&repo, &request, &snapshot).await?,
        change_id: None,
        frontier: BTreeMap::new(),
        deltas: BTreeMap::new(),
        objects: Vec::new(),
        published_slabs: Vec::new(),
        has_more: false,
    };
    if response.refresh_required {
        response.frontier = request.frontier;
    } else {
        select_deltas(&repo, &snapshot, &request, limits, &mut response).await?;
    }
    snapshot.finish().await?;
    if request.include_objects {
        let objects = add_sync_objects(state, &repo, &mut response, limits.max_inline_bytes);
        read_unchanged(state, &repo, objects).await?;
    }
    credit_deltas(state, &repo, &mut response.deltas).await?;
    Ok(response)
}

async fn needs_snapshot_refresh(
    repo: &NativeRepo,
    request: &SyncRequest,
    snapshot: &NativeCheckoutSnapshot,
) -> Result<bool, ApiError> {
    let mut refresh_required = false;
    for (zone, head) in &snapshot.heads {
        let known = request.frontier.get(zone).copied().unwrap_or(0);
        let installed = request
            .checkout
            .as_ref()
            .and_then(|checkout| checkout.frontier.get(zone))
            .copied()
            .unwrap_or(known);
        if known.max(installed) > head.head_seq {
            return Err(ApiError::conflict(format!(
                "client frontier for zone {zone} is ahead of the server"
            )));
        }
        if let Err(error) = ensure_after_floor(zone, known.min(installed), head) {
            if !request.checkout.as_ref().is_some_and(|checkout| {
                checkout.policy_digest == repo.policy_digest
                    && checkout.incarnation_id == repo.incarnation_id
            }) || !snapshot.history_was_pruned(zone).await?
            {
                return Err(error);
            }
            refresh_required |= known <= head.history_floor_seq;
        }
    }
    Ok(refresh_required)
}

async fn select_deltas(
    repo: &NativeRepo,
    snapshot: &NativeCheckoutSnapshot,
    request: &SyncRequest,
    limits: SyncLimits,
    response: &mut SyncResponse,
) -> Result<(), ApiError> {
    let mut remaining_deltas = limits.max_deltas;
    let mut remaining_ops = limits.max_ops;
    let mut remaining_bytes = limits.max_bytes;
    let mut delivered_any = false;
    for (zone, current) in &snapshot.heads {
        let known = request.frontier.get(zone).copied().unwrap_or(0);
        if known == current.head_seq {
            response.frontier.insert(zone.clone(), current.head_seq);
            continue;
        }
        if remaining_deltas == 0 || (delivered_any && (remaining_ops == 0 || remaining_bytes == 0))
        {
            response.frontier.insert(zone.clone(), known);
            response.has_more = true;
            continue;
        }
        let page = snapshot
            .deltas_after(
                zone,
                known,
                NativeDeltaPageLimit {
                    max_deltas: remaining_deltas,
                    max_ops: remaining_ops,
                    max_bytes: remaining_bytes,
                    allow_first_oversized: !delivered_any,
                },
            )
            .await?;
        if page
            .deltas
            .first()
            .is_some_and(|delta| delta.parent_seq != known)
        {
            return Err(ApiError::conflict(format!(
                "zone {zone} history through sequence {known} was rebuilt or pruned; clone again with scope clone --native"
            )));
        }
        let delivered_seq = page.deltas.last().map_or(known, |delta| delta.zone_seq);
        response.frontier.insert(zone.clone(), delivered_seq);
        if delivered_seq < current.head_seq {
            response.has_more = true;
        }
        if page.deltas.is_empty() {
            continue;
        }
        delivered_any = true;
        remaining_deltas = remaining_deltas.saturating_sub(page.deltas.len());
        remaining_ops = remaining_ops.saturating_sub(page.ops);
        remaining_bytes = remaining_bytes.saturating_sub(page.bytes);
        let zone_deltas = page
            .deltas
            .into_iter()
            .zip(&page.sources)
            .map(|delta| redact_delta(repo, zone, delta))
            .collect::<Vec<ZoneDelta>>();
        response.deltas.insert(zone.clone(), zone_deltas);
    }
    if !response.has_more {
        response.change_id = snapshot.change_id;
    }
    Ok(())
}

async fn add_sync_objects(
    state: &AppState,
    repo: &NativeRepo,
    response: &mut SyncResponse,
    mut remaining_inline_bytes: u64,
) -> Result<(), ApiError> {
    let store = state.metadata.native_vcs();
    for (zone, zone_deltas) in &response.deltas {
        let ids = zone_deltas
            .iter()
            .flat_map(|delta| &delta.ops)
            .filter_map(|op| match op {
                DeltaOp::Upsert { object_id, .. } => Some(*object_id),
                DeltaOp::Delete { .. } => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let stored = store
            .published_objects(&repo.repo_id, std::slice::from_ref(zone), &ids)
            .await?
            .into_iter()
            .filter(|object| {
                if object.location != NativeObjectLocation::Inline {
                    return true;
                }
                let Some(next) = remaining_inline_bytes.checked_sub(object.size_bytes) else {
                    return false;
                };
                remaining_inline_bytes = next;
                true
            })
            .collect();
        let located = storage::locate(state, repo.incarnation(), stored, true).await?;
        response
            .objects
            .extend(located.inline.into_iter().map(|(id, bytes)| WireObject {
                zone: zone.clone(),
                id,
                bytes,
            }));
        if !located.slabs.is_empty() {
            let ids = located
                .slabs
                .into_keys()
                .map(|slab| slab.slab_id)
                .collect::<Vec<_>>();
            response.published_slabs.extend(
                store
                    .published_slabs(
                        &repo.repo_id,
                        &repo.incarnation_id,
                        std::slice::from_ref(zone),
                        Some(&ids),
                    )
                    .await?
                    .into_iter()
                    .map(descriptor),
            );
        }
    }
    Ok(())
}

pub(super) async fn slab(
    state: &AppState,
    repo: NativeRepo,
    zone: &str,
    slab_id: &str,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let not_found = || ApiError::not_found("slab not found");
    let zone = ZoneId::parse(zone).map_err(|_| not_found())?;
    if !repo.reads_zone(&zone) {
        return Err(not_found());
    }
    ensure_current_policy(state, &repo).await?;
    read_unchanged(state, &repo, slab_objects(state, &repo, zone, slab_id)).await
}

async fn slab_objects(
    state: &AppState,
    repo: &NativeRepo,
    zone: ZoneId,
    slab_id: &str,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let not_found = || ApiError::not_found("slab not found");
    let store = state.metadata.native_vcs();
    let record = store
        .slab(&repo.repo_id, &repo.incarnation_id, &zone, slab_id)
        .await?
        .ok_or_else(not_found)?;
    let referenced = store
        .slab_object_ids(&repo.repo_id, &zone, &record.slab_id, &repo.incarnation_id)
        .await?;
    if referenced.is_empty() {
        return Err(not_found());
    }
    let slab = storage::SlabRef {
        zone,
        slab_id: record.slab_id,
        object_key: record.object_key,
    };
    storage::open_slab(
        state,
        repo.incarnation(),
        &slab,
        referenced,
        storage::SlabRead::Whole,
    )
    .await
}

pub(super) async fn objects(
    state: &AppState,
    repo: NativeRepo,
    request: ObjectsRequest,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, ApiError> {
    let wanted = request.object_ids.into_iter().collect::<BTreeSet<_>>();
    if wanted.len() > MAX_WANTED_OBJECTS {
        return Err(ApiError::bad_request(format!(
            "a native object fetch can request at most {MAX_WANTED_OBJECTS} objects"
        )));
    }
    ensure_current_policy(state, &repo).await?;
    let wanted = wanted.into_iter().collect::<Vec<_>>();
    let objects = storage::load_objects(state, &repo, &wanted, MAX_FETCH_BYTES, true);
    read_unchanged(state, &repo, objects).await
}

fn pin(
    state: &AppState,
    repo: &NativeRepo,
    snapshot: &mut NativeCheckoutSnapshot,
    previous: Option<&str>,
) -> Result<String, ApiError> {
    let invalid = || {
        ApiError::conflict(
            "native sync snapshot expired or invalid, retry from the original checkout",
        )
    };
    let scope = serde_json::to_vec(&(
        "scope/native-sync/v1",
        &repo.repo_id,
        &repo.incarnation_id,
        &repo.view,
        &repo.policy_digest,
        snapshot
            .heads
            .iter()
            .map(|(zone, head)| (zone, head.history_floor_seq))
            .collect::<Vec<_>>(),
    ))
    .map_err(ApiError::internal)?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&state.cursor_signing_key).map_err(ApiError::internal)?;
    mac.update(&scope);
    if let Some(token) = previous {
        let (payload, tag) = token.split_once('.').ok_or_else(invalid)?;
        mac.update(payload.as_bytes());
        mac.verify_slice(&URL_SAFE_NO_PAD.decode(tag).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let (heads, change_id): (Vec<u64>, Option<ChangeId>) =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?)
                .map_err(|_| invalid())?;
        if heads.len() != snapshot.heads.len() {
            return Err(invalid());
        }
        for (head, target) in snapshot.heads.values_mut().zip(heads) {
            if !(head.history_floor_seq..=head.head_seq).contains(&target) {
                return Err(invalid());
            }
            head.head_seq = target;
        }
        snapshot.change_id = change_id;
        return Ok(token.to_string());
    }
    let heads = snapshot
        .heads
        .values()
        .map(|head| head.head_seq)
        .collect::<Vec<_>>();
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&(heads, snapshot.change_id)).map_err(ApiError::internal)?);
    mac.update(payload.as_bytes());
    Ok(format!(
        "{payload}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    ))
}

pub(super) const PROJECTED_MESSAGE: &str = "Projected public update";

pub(super) struct Credit {
    pub(super) author: String,
    pub(super) message: String,
    pub(super) time: Option<i64>,
}

pub(super) fn credit_parts(
    repo: &NativeRepo,
    (author, message, time): (&str, &str, i64),
    partial: bool,
) -> Credit {
    let full = repo.is_full();
    if partial && !full && author != REBUILD_AUTHOR {
        return Credit {
            author: String::new(),
            message: PROJECTED_MESSAGE.to_string(),
            time: None,
        };
    }
    Credit {
        author: author.to_string(),
        message: message.to_string(),
        time: (full || author != REBUILD_AUTHOR).then_some(time),
    }
}

pub(super) fn credit(repo: &NativeRepo, change: &NativeChange, shown: usize) -> Credit {
    let total = change
        .zones
        .iter()
        .map(|zone| zone.ops.len())
        .sum::<usize>();
    let parts = (
        change.author_id.as_str(),
        change.message.as_str(),
        change.occurred_at_unix,
    );
    credit_parts(repo, parts, change.other_zones || shown < total)
}

pub(super) async fn handles(
    state: &AppState,
    authors: impl IntoIterator<Item = String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    let ids = authors
        .into_iter()
        .filter(|author| !matches!(author.as_str(), "" | REBUILD_AUTHOR))
        .filter(|author| github_change_author_label(author).is_none())
        .collect::<BTreeSet<_>>();
    Ok(state
        .metadata
        .auth()
        .users_by_ids(ids)
        .await?
        .into_iter()
        .map(|(id, user)| (id, user.handle))
        .collect())
}

fn redact_delta(
    repo: &NativeRepo,
    zone: &ZoneId,
    (mut delta, source): (ZoneDelta, &NativeDeltaSource),
) -> ZoneDelta {
    let total = delta.ops.len();
    delta.ops.retain(|op| repo.shows(zone, op.path()));
    let other = source.has_other_zones
        || source
            .sibling_zones
            .iter()
            .any(|sibling| !repo.reads_zone(sibling));
    let parts = (
        delta.author_id.as_str(),
        delta.message.as_str(),
        delta.occurred_at_unix,
    );
    let credit = credit_parts(repo, parts, other || delta.ops.len() < total);
    delta.author_id = credit.author;
    delta.message = credit.message;
    delta.occurred_at_unix = credit.time.unwrap_or(0);
    delta
}

async fn credit_deltas(
    state: &AppState,
    repo: &NativeRepo,
    deltas: &mut BTreeMap<ZoneId, Vec<ZoneDelta>>,
) -> Result<(), ApiError> {
    if repo.is_full() {
        return Ok(());
    }
    let authors = deltas
        .values()
        .flatten()
        .map(|delta| delta.author_id.clone())
        .collect::<Vec<_>>();
    let handles = handles(state, authors).await?;
    for delta in deltas.values_mut().flatten() {
        if delta.author_id != REBUILD_AUTHOR {
            delta.author_id = handles.get(&delta.author_id).cloned().unwrap_or_default();
        }
    }
    Ok(())
}
