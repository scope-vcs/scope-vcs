use super::access::NativeRepo;
use crate::error::ApiError;
use scope_domain::{
    repo_control::REPO_CONTROL_ROOT,
    views::{ViewId, Views, ZoneId},
};
use scope_postgres::db::{NativeCheckoutSnapshot, NativeManifestChunkMeta, NativeManifestIndex};
use scope_vcs::{
    ManifestChunkPage, ObjectId, ZoneFrontierSummary, ZoneManifest, chunked_manifest_root,
    manifest_id,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PAGE_ENTRIES: u32 = 65_536;

#[derive(Default)]
pub(super) struct ManifestPage {
    pub(super) zones: Vec<ZoneFrontierSummary>,
    pub(super) inline: BTreeMap<ZoneId, Vec<u8>>,
    pub(super) chunks: Vec<ManifestChunkPage>,
    pub(super) next_cursor: Option<String>,
}

fn manifest_changed() -> ApiError {
    ApiError::conflict("the zone manifest changed while it was being read; open again")
}

pub(super) fn visible_bytes(
    views: &Views,
    view: &ViewId,
    zone: &ZoneId,
    bytes: Vec<u8>,
) -> Result<(ObjectId, Vec<u8>), ApiError> {
    let manifest = ZoneManifest::decode_canonical(&bytes).map_err(|error| {
        ApiError::internal_message(format!("stored manifest chunk is unreadable: {error}"))
    })?;
    if manifest
        .entries()
        .iter()
        .all(|entry| views.shows(view, &entry.path, zone))
    {
        return Ok((manifest_id(&bytes), bytes));
    }
    let shown = ZoneManifest::from_entries(
        manifest
            .into_entries()
            .into_iter()
            .filter(|entry| views.shows(view, &entry.path, zone))
            .collect(),
    )
    .map_err(|error| ApiError::internal_message(error.to_string()))?
    .encode_canonical();
    Ok((manifest_id(&shown), shown))
}

fn parse_cursor(
    cursor: Option<&str>,
    snapshot_id: &str,
) -> Result<Option<(ZoneId, usize)>, ApiError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let bad =
        || ApiError::bad_request("invalid native manifest cursor; open again without a cursor");
    let (identity, position) = cursor.split_once(':').ok_or_else(bad)?;
    if identity != snapshot_id {
        return Err(manifest_changed());
    }
    let (zone, index) = position.rsplit_once(':').ok_or_else(bad)?;
    Ok(Some((
        ZoneId::parse(zone).map_err(|_| bad())?,
        index.parse().map_err(|_| bad())?,
    )))
}

fn may_hide_paths(chunks: &[NativeManifestChunkMeta], index: usize) -> bool {
    let high = format!("{REPO_CONTROL_ROOT}0");
    chunks[index].key.as_str() < high.as_str()
        && chunks
            .get(index + 1)
            .is_none_or(|next| next.key.as_str() > REPO_CONTROL_ROOT)
}

fn select(
    indexes: &BTreeMap<ZoneId, NativeManifestIndex>,
    start: Option<(ZoneId, usize)>,
    max_entries: u64,
) -> (Vec<(ZoneId, usize)>, Option<String>) {
    let mut selected = Vec::new();
    let mut entries = 0_u64;
    for (zone, index) in indexes {
        for (position, chunk) in index.chunks.iter().enumerate() {
            if start
                .as_ref()
                .is_some_and(|(from, idx)| (zone, position) < (from, *idx))
            {
                continue;
            }
            if !selected.is_empty() && entries.saturating_add(chunk.entry_count) > max_entries {
                return (selected, Some(format!("{zone}:{position}")));
            }
            entries = entries.saturating_add(chunk.entry_count);
            selected.push((zone.clone(), position));
        }
    }
    (selected, None)
}

pub(super) async fn page(
    snapshot: &NativeCheckoutSnapshot,
    snapshot_id: &str,
    repo: &NativeRepo,
    cursor: Option<&str>,
    max_entries: u32,
) -> Result<ManifestPage, ApiError> {
    let start = parse_cursor(cursor, snapshot_id)?;
    let indexes = snapshot.zone_manifest_indexes().await?;
    let views = repo.repo_config.views();
    let full = views.is_full(&repo.view);
    let (selected, next_cursor) = select(
        &indexes,
        start,
        u64::from(max_entries.clamp(1, MAX_PAGE_ENTRIES)),
    );
    let mut wanted = BTreeMap::<ZoneId, BTreeSet<usize>>::new();
    for (zone, position) in &selected {
        wanted.entry(zone.clone()).or_default().insert(*position);
    }
    if !full {
        for (zone, index) in &indexes {
            wanted
                .entry(zone.clone())
                .or_default()
                .extend((0..index.chunks.len()).filter(|i| may_hide_paths(&index.chunks, *i)));
        }
    }
    let mut fetched = Vec::new();
    for (zone, positions) in wanted {
        if positions.is_empty() {
            continue;
        }
        let chunks = &indexes[&zone].chunks;
        let keys = positions
            .iter()
            .map(|&p| chunks[p].key.clone())
            .collect::<Vec<_>>();
        let mut stored = snapshot.zone_manifest_chunks(&zone, &keys).await?;
        for position in positions {
            let meta = &chunks[position];
            let bytes = stored.remove(&meta.key).ok_or_else(manifest_changed)?;
            fetched.push((
                zone.clone(),
                position,
                meta.chunk_id,
                bytes,
                !full && may_hide_paths(chunks, position),
            ));
        }
    }
    let (views, view) = (views.clone(), repo.view.clone());
    let mut visible = tokio::task::spawn_blocking(move || {
        fetched
            .into_iter()
            .map(|(zone, position, chunk_id, bytes, filter)| {
                if manifest_id(&bytes) != chunk_id {
                    return Err(manifest_changed());
                }
                let entry = if filter {
                    visible_bytes(&views, &view, &zone, bytes)?
                } else {
                    (chunk_id, bytes)
                };
                Ok(((zone, position), entry))
            })
            .collect::<Result<BTreeMap<_, _>, ApiError>>()
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("manifest page task failed: {error}")))??;
    let zones = indexes
        .iter()
        .map(|(zone, index)| {
            let ids = (0..index.chunks.len())
                .map(|position| {
                    visible
                        .get(&(zone.clone(), position))
                        .map_or(index.chunks[position].chunk_id, |(id, _)| *id)
                })
                .collect::<Vec<_>>();
            ZoneFrontierSummary {
                zone: zone.clone(),
                head_seq: index.head_seq,
                manifest_id: (!ids.is_empty()).then(|| chunked_manifest_root(&ids)),
            }
        })
        .collect();
    let chunks = selected
        .into_iter()
        .map(|(zone, position)| {
            let (_, bytes) = visible.remove(&(zone.clone(), position)).ok_or_else(|| {
                ApiError::internal_message("a selected manifest chunk is missing")
            })?;
            Ok(ManifestChunkPage {
                zone,
                index: u32::try_from(position)
                    .map_err(|_| ApiError::internal_message("manifest chunk index overflow"))?,
                bytes,
            })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok(ManifestPage {
        zones,
        inline: BTreeMap::new(),
        chunks,
        next_cursor: next_cursor.map(|cursor| format!("{snapshot_id}:{cursor}")),
    })
}
