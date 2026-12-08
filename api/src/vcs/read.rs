use super::{access::NativeRepo, manifest_pages, rebuild::ensure_current_policy, storage};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_postgres::db::{
    NativeDeltaPageLimit, NativeObjectLocation, NativeSlabRecord, NativeZoneFrontier,
    NativeZoneHead,
};
use scope_vcs::{
    DeltaOp, MAIN_REF, NATIVE_PROTOCOL_VERSION, ObjectId, ObjectsRequest, OpenRequest,
    OpenResponse, PublishedSlabDescriptor, SyncRequest, SyncResponse, WireObject, ZoneDelta,
    ZoneFrontierSummary, encode_object_frames,
};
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
    ensure_current_policy(state, &repo).await?;
    let store = state.metadata.native_vcs();
    let page = match request.max_manifest_entries {
        Some(max_entries) => {
            manifest_pages::page(
                state,
                &repo,
                request.manifest_cursor.as_deref(),
                max_entries,
            )
            .await?
        }
        None => inline_manifests(state, &repo).await?,
    };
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
        change_id: store.latest_change(&repo.repo_id, &repo.zones).await?,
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
    state: &AppState,
    repo: &NativeRepo,
) -> Result<manifest_pages::ManifestPage, ApiError> {
    let frontiers = state
        .metadata
        .native_vcs()
        .zone_frontiers(&repo.repo_id, &repo.zones)
        .await?;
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
    sync_with_limits(state, repo, request, DEFAULT_SYNC_LIMITS).await
}

pub(super) async fn sync_with_limits(
    state: &AppState,
    repo: NativeRepo,
    request: SyncRequest,
    limits: SyncLimits,
) -> Result<SyncResponse, ApiError> {
    ensure_main(&request.ref_name)?;
    ensure_current_policy(state, &repo).await?;
    let store = state.metadata.native_vcs();
    let heads = store.zone_heads(&repo.repo_id, &repo.zones).await?;
    let views = repo.repo_config.views();
    let mut deltas = BTreeMap::new();
    let mut frontier = BTreeMap::new();
    let mut objects = Vec::new();
    let mut slab_ids = BTreeMap::<ZoneId, BTreeSet<String>>::new();
    let mut remaining_deltas = limits.max_deltas;
    let mut remaining_ops = limits.max_ops;
    let mut remaining_bytes = limits.max_bytes;
    let mut remaining_inline_bytes = limits.max_inline_bytes;
    let mut delivered_any = false;
    let mut has_more = false;
    let mut last_change_id = None;
    for (zone, current) in heads {
        let known = request.frontier.get(&zone).copied().unwrap_or(0);
        if known > current.head_seq {
            return Err(ApiError::conflict(format!(
                "client frontier for zone {zone} is ahead of the server"
            )));
        }
        ensure_after_floor(&zone, known, &current)?;
        if known == current.head_seq {
            frontier.insert(zone, current.head_seq);
            continue;
        }
        if remaining_deltas == 0 || (delivered_any && (remaining_ops == 0 || remaining_bytes == 0))
        {
            frontier.insert(zone, known);
            has_more = true;
            continue;
        }
        let page = store
            .zone_deltas_after(
                &repo.repo_id,
                &zone,
                known,
                current.head_seq,
                NativeDeltaPageLimit {
                    max_deltas: remaining_deltas,
                    max_ops: remaining_ops,
                    max_bytes: remaining_bytes,
                    allow_first_oversized: !delivered_any,
                },
            )
            .await?;
        ensure_after_floor(
            &zone,
            known,
            &NativeZoneHead {
                history_floor_seq: page.history_floor_seq,
                ..current
            },
        )?;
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
        frontier.insert(zone.clone(), delivered_seq);
        if delivered_seq < current.head_seq {
            has_more = true;
        }
        if page.deltas.is_empty() {
            continue;
        }
        delivered_any = true;
        remaining_deltas = remaining_deltas.saturating_sub(page.deltas.len());
        remaining_ops = remaining_ops.saturating_sub(page.ops);
        remaining_bytes = remaining_bytes.saturating_sub(page.bytes);
        if let Some(last) = page.deltas.last() {
            last_change_id = Some(last.change_id);
        }
        let zone_deltas = page
            .deltas
            .into_iter()
            .map(|mut delta| {
                delta
                    .ops
                    .retain(|op| views.shows(&repo.view, op.path(), &zone));
                delta
            })
            .collect::<Vec<ZoneDelta>>();
        if request.include_objects {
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
                .published_objects(&repo.repo_id, std::slice::from_ref(&zone), &ids)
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
            let located = storage::locate(state, repo.incarnation(), stored).await?;
            objects.extend(located.inline.into_iter().map(|(id, bytes)| WireObject {
                zone: zone.clone(),
                id,
                bytes,
            }));
            if !located.slabs.is_empty() {
                slab_ids
                    .entry(zone.clone())
                    .or_default()
                    .extend(located.slabs.into_keys().map(|slab| slab.slab_id));
            }
        }
        deltas.insert(zone, zone_deltas);
    }
    let mut published_slabs = Vec::new();
    for (zone, ids) in slab_ids {
        let ids = ids.into_iter().collect::<Vec<_>>();
        published_slabs.extend(
            store
                .published_slabs(
                    &repo.repo_id,
                    &repo.incarnation_id,
                    std::slice::from_ref(&zone),
                    Some(&ids),
                )
                .await?
                .into_iter()
                .map(descriptor),
        );
    }
    let change_id = if has_more {
        last_change_id
    } else {
        store.latest_change(&repo.repo_id, &repo.zones).await?
    };
    Ok(SyncResponse {
        incarnation_id: Some(repo.incarnation_id),
        change_id,
        frontier,
        deltas,
        objects,
        published_slabs,
        has_more,
    })
}

fn frames(objects: &BTreeMap<ObjectId, Vec<u8>>) -> Vec<u8> {
    let framed = objects
        .iter()
        .map(|(id, bytes)| (*id, bytes.as_slice()))
        .collect::<Vec<_>>();
    encode_object_frames(&framed)
}

pub(super) async fn slab(
    state: &AppState,
    repo: NativeRepo,
    zone: &str,
    slab_id: &str,
) -> Result<Vec<u8>, ApiError> {
    let not_found = || ApiError::not_found("slab not found");
    let zone = ZoneId::parse(zone).map_err(|_| not_found())?;
    if !repo.reads_zone(&zone) {
        return Err(not_found());
    }
    ensure_current_policy(state, &repo).await?;
    let store = state.metadata.native_vcs();
    let record = store
        .slab(&repo.repo_id, &repo.incarnation_id, &zone, slab_id)
        .await?
        .ok_or_else(not_found)?;
    let referenced = store
        .slab_object_ids(&repo.repo_id, &zone, &record.slab_id)
        .await?;
    if referenced.is_empty() {
        return Err(not_found());
    }
    let slab = storage::SlabRef {
        zone,
        slab_id: record.slab_id,
        object_key: record.object_key,
    };
    let objects = storage::open_slab(state, &repo, &slab, referenced).await?;
    Ok(frames(&objects))
}

pub(super) async fn objects(
    state: &AppState,
    repo: NativeRepo,
    request: ObjectsRequest,
) -> Result<Vec<u8>, ApiError> {
    let wanted = request.object_ids.into_iter().collect::<BTreeSet<_>>();
    if wanted.len() > MAX_WANTED_OBJECTS {
        return Err(ApiError::bad_request(format!(
            "a native object fetch can request at most {MAX_WANTED_OBJECTS} objects"
        )));
    }
    ensure_current_policy(state, &repo).await?;
    let wanted = wanted.into_iter().collect::<Vec<_>>();
    let objects = storage::load_objects(state, &repo, &wanted, MAX_FETCH_BYTES).await?;
    Ok(frames(&objects))
}
