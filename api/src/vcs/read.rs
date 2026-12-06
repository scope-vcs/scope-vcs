use super::{access::NativeRepo, storage};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_postgres::db::{
    NativeDeltaPageLimit, NativeObjectLocation, NativePolicyRules, NativeSlabRecord,
    NativeZoneFrontier,
};
use scope_vcs::{
    DeltaOp, HashDomain, MAIN_REF, NATIVE_PROTOCOL_VERSION, ObjectId, ObjectsRequest, OpenRequest,
    OpenResponse, PublishedSlabDescriptor, SyncRequest, SyncResponse, WireObject, ZoneDelta,
    ZoneFrontierSummary, ZoneManifest, encode_object_frames,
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

pub(super) fn ensure_main(ref_name: &str) -> Result<(), ApiError> {
    if ref_name == MAIN_REF {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "native VCS serves only the {MAIN_REF} ref"
        )))
    }
}

pub(super) async fn ensure_current_policy(
    state: &AppState,
    repo: &NativeRepo,
    zones: &[ZoneId],
) -> Result<(), ApiError> {
    let store = state.metadata.native_vcs();
    let files = &repo.repo_config.files;
    let views = repo.repo_config.views();
    let heads = store.zone_heads(&repo.repo_id, zones).await?;
    for (zone, head) in heads {
        if head.head_seq == 0
            || (!repo.policy_digest.is_empty() && head.policy_digest == repo.policy_digest)
        {
            continue;
        }
        let mut rules = NativePolicyRules::default();
        for rule in &files.rules {
            let (base, recursive) = match rule.path.strip_suffix("/**") {
                Some(base) => (base.to_string(), true),
                None => (rule.path.clone(), false),
            };
            match (rule.zone == zone, recursive) {
                (true, true) => rules.recursive_own.push(base),
                (true, false) => rules.exact_own.push(base),
                (false, _) => rules.foreign.push(base),
            }
        }
        for rewrite in &repo.repo_config.history.rewrites {
            if rewrite.action.redacted_zone(views, views, &zone) != zone {
                let base = rewrite
                    .path
                    .strip_suffix("/**")
                    .unwrap_or(&rewrite.path)
                    .to_string();
                rules.foreign.push(base);
            }
        }
        if files.default != zone || !rules.foreign.is_empty() {
            let candidates = store
                .zone_policy_candidates(&repo.repo_id, &zone, &rules, files.default != zone)
                .await?;
            if candidates.iter().any(|path| {
                repo.repo_config.label_for_path(path) != zone
                    || repo.repo_config.history_redacted_zone(path, &zone) != zone
            }) {
                return Err(ApiError::conflict(
                    "repository visibility policy changed; native zone rebuild required",
                ));
            }
        }
        if !repo.policy_digest.is_empty()
            && let Err(error) = store
                .mark_policy_digest(&repo.repo_id, &zone, head.head_seq, &repo.policy_digest)
                .await
        {
            tracing::warn!(%error, %zone, "failed to record the native zone policy digest");
        }
    }
    Ok(())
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
    let (Some(id), Some(bytes)) = (frontier.manifest_id, frontier.manifest.as_ref()) else {
        return Ok(None);
    };
    let manifest = ZoneManifest::decode_canonical(bytes).map_err(|error| {
        ApiError::internal_message(format!("stored zone manifest is unreadable: {error}"))
    })?;
    let views = repo.repo_config.views();
    let entries = manifest.entries();
    if entries
        .iter()
        .all(|entry| views.shows(&repo.view, &entry.path, &frontier.zone))
    {
        return Ok(Some((id, bytes.clone())));
    }
    let shown = entries
        .iter()
        .filter(|entry| views.shows(&repo.view, &entry.path, &frontier.zone))
        .cloned()
        .collect();
    let filtered = ZoneManifest::from_entries(shown)
        .map_err(|error| ApiError::internal_message(error.to_string()))?
        .encode_canonical();
    Ok(Some((
        ObjectId::hash(HashDomain::Manifest, &filtered),
        filtered,
    )))
}

pub(super) async fn open(
    state: &AppState,
    repo: NativeRepo,
    request: OpenRequest,
) -> Result<OpenResponse, ApiError> {
    ensure_main(&request.ref_name)?;
    ensure_current_policy(state, &repo, &repo.zones).await?;
    let store = state.metadata.native_vcs();
    let frontiers = store.zone_frontiers(&repo.repo_id, &repo.zones).await?;
    let mut zones = Vec::with_capacity(frontiers.len());
    let mut inline_manifests = BTreeMap::new();
    for frontier in frontiers.values() {
        let manifest = visible_manifest(&repo, frontier)?;
        zones.push(ZoneFrontierSummary {
            zone: frontier.zone.clone(),
            head_seq: frontier.head_seq,
            manifest_id: manifest.as_ref().map(|(id, _)| *id),
        });
        if let Some((_, bytes)) = manifest {
            inline_manifests.insert(frontier.zone.clone(), bytes);
        }
    }
    let published_slabs = if request.include_history {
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
        zones,
        inline_manifests,
        published_slabs,
    })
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
    ensure_current_policy(state, &repo, &repo.zones).await?;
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
            let located = storage::locate(state, &repo.repo_id, stored).await?;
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
    ensure_current_policy(state, &repo, std::slice::from_ref(&zone)).await?;
    let record = state
        .metadata
        .native_vcs()
        .slab(&repo.repo_id, &repo.incarnation_id, &zone, slab_id)
        .await?
        .ok_or_else(not_found)?;
    let slab = storage::SlabRef {
        zone,
        slab_id: record.slab_id,
        object_key: record.object_key,
    };
    let objects = storage::open_slab(state, &repo, &slab, None).await?;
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
    ensure_current_policy(state, &repo, &repo.zones).await?;
    let wanted = wanted.into_iter().collect::<Vec<_>>();
    let objects = storage::load_objects(state, &repo, &wanted, MAX_FETCH_BYTES).await?;
    Ok(frames(&objects))
}
