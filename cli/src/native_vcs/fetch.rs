use super::{
    client::NativeRemote,
    store::{NativeStore, ZoneState},
};
use anyhow::Context;
use scope_domain::views::{ViewId, Views, ZoneId};
use scope_vcs::{
    ChangeId, HashDomain, MAIN_REF, ObjectId, OpenRequest, OpenResponse, PublishedSlabDescriptor,
    SyncRequest, UnionEntry, WireObject, ZoneManifest, union_view_manifests,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_WANTED_OBJECTS: usize = 4096;
const MAX_WANTED_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct ViewDefinitionsChanged;

impl std::fmt::Display for ViewDefinitionsChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("repository view definitions changed on the server; refresh and retry")
    }
}

impl std::error::Error for ViewDefinitionsChanged {}

#[derive(Debug, Default)]
pub(super) struct FetchStats {
    pub objects_received: usize,
    pub objects_stored: usize,
    pub slabs_fetched: usize,
}

pub(super) struct Synced {
    pub change_id: Option<ChangeId>,
    pub delta_changes: BTreeSet<ChangeId>,
}

pub(super) struct ViewContext<'a> {
    pub remote: &'a NativeRemote<'a>,
    pub store: &'a NativeStore,
    pub views: &'a Views,
    pub view: &'a ViewId,
}

impl ViewContext<'_> {
    fn complete(&self) -> bool {
        self.views.is_full(self.view)
    }

    pub(super) fn open(&self, stats: &mut FetchStats) -> anyhow::Result<OpenResponse> {
        let response = self.remote.open(self.view, &head_open_request())?;
        self.store
            .check_incarnation(response.incarnation_id.as_deref())?;
        self.check_view_zones(response.zones.iter().map(|summary| &summary.zone))?;
        self.install_open(&response)?;
        self.fetch_slabs(&response.published_slabs, stats)?;
        Ok(response)
    }

    fn check_view_zones<'a>(
        &self,
        zones: impl IntoIterator<Item = &'a ZoneId>,
    ) -> anyhow::Result<()> {
        let expected_zones = self
            .views
            .view_zones(self.view)
            .into_iter()
            .collect::<BTreeSet<_>>();
        let received_zones = zones.into_iter().cloned().collect::<BTreeSet<_>>();
        if received_zones != expected_zones {
            return Err(ViewDefinitionsChanged.into());
        }
        Ok(())
    }

    pub(super) fn install_open(&self, response: &OpenResponse) -> anyhow::Result<()> {
        let single_zone = response.zones.len() == 1;
        let mut opened_frontier = BTreeMap::new();
        for summary in &response.zones {
            opened_frontier.insert(summary.zone.clone(), summary.head_seq);
            let manifest = match (
                summary.manifest_id,
                response.inline_manifests.get(&summary.zone),
            ) {
                (Some(id), Some(bytes)) => {
                    if ObjectId::hash(HashDomain::Manifest, bytes) != id {
                        anyhow::bail!("zone {} manifest does not match its hash", summary.zone);
                    }
                    Some(
                        ZoneManifest::decode_canonical(bytes)
                            .with_context(|| format!("decode zone {} manifest", summary.zone))?,
                    )
                }
                (None, _) => Some(ZoneManifest::empty()),
                (Some(_), None) => None,
            };
            self.store.update_zone_state(&summary.zone, |current| {
                if !ZoneState::should_replace_with(
                    current.as_ref(),
                    summary.head_seq,
                    self.complete(),
                ) {
                    return Ok((None, ()));
                }
                let Some(manifest) = manifest else {
                    anyhow::bail!("Scope did not send the {} zone manifest", summary.zone);
                };
                let preserved_change = if single_zone {
                    response.change_id
                } else {
                    current
                        .filter(|existing| existing.head_seq == summary.head_seq)
                        .and_then(|existing| existing.last_change_id)
                };
                let state = ZoneState::from_manifest(
                    summary.head_seq,
                    self.complete(),
                    manifest,
                    preserved_change,
                );
                Ok((Some(state), ()))
            })?;
        }
        self.store
            .record_provenance(&opened_frontier, response.change_id)?;
        Ok(())
    }

    pub(super) fn fetch_slabs(
        &self,
        slabs: &[PublishedSlabDescriptor],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        for slab in slabs {
            let objects = self.remote.slab(self.view, &slab.zone, &slab.slab_id)?;
            stats.slabs_fetched += 1;
            self.install_objects(
                objects.iter().map(|(id, bytes)| (id, bytes.as_slice())),
                stats,
            )?;
        }
        Ok(())
    }

    fn install_objects<'b>(
        &self,
        objects: impl IntoIterator<Item = (&'b ObjectId, &'b [u8])>,
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        for (id, bytes) in objects {
            stats.objects_received += 1;
            if self.store.put_object(id, bytes)? {
                stats.objects_stored += 1;
            }
        }
        Ok(())
    }

    fn install_wire_objects(
        &self,
        objects: &[WireObject],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        self.install_objects(
            objects
                .iter()
                .map(|object| (&object.id, object.bytes.as_slice())),
            stats,
        )
    }

    pub(super) fn needs_open(&self) -> anyhow::Result<bool> {
        needs_open(self.store, self.views, self.view)
    }

    pub(super) fn sync(&self, stats: &mut FetchStats) -> anyhow::Result<Synced> {
        let mut delta_changes = BTreeSet::new();
        loop {
            let frontier = self.store.frontier(self.views, self.view)?;
            let response = self.remote.sync(
                self.view,
                &SyncRequest {
                    ref_name: MAIN_REF.to_string(),
                    frontier: frontier.clone(),
                    include_objects: true,
                },
            )?;
            self.store
                .check_incarnation(response.incarnation_id.as_deref())?;
            self.check_view_zones(response.frontier.keys())?;
            self.install_wire_objects(&response.objects, stats)?;
            self.fetch_slabs(&response.published_slabs, stats)?;
            let mut advanced = false;
            for (zone, head) in &response.frontier {
                let previous = frontier.get(zone).copied().unwrap_or(0);
                let zone_deltas = response
                    .deltas
                    .get(zone)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let zone_advanced = self.store.update_zone_state(zone, |current| {
                    let mut state = current.unwrap_or(ZoneState {
                        complete: self.complete(),
                        ..ZoneState::default()
                    });
                    if state.head_seq > *head {
                        return Ok((None, state.head_seq > previous));
                    }
                    if state.head_seq == *head {
                        if state.head_seq > previous {
                            return Ok((None, true));
                        }
                        return Ok((None, false));
                    }
                    if state.head_seq != previous {
                        anyhow::bail!("zone {zone} changed locally during sync; run it again");
                    }
                    for delta in zone_deltas {
                        state.apply(delta, self.complete())?;
                    }
                    if state.head_seq != *head {
                        anyhow::bail!("Scope sent an incomplete delta chain for zone {zone}");
                    }
                    let moved = state.head_seq > previous;
                    Ok((Some(state), moved))
                })?;
                for delta in zone_deltas {
                    delta_changes.insert(delta.change_id);
                }
                advanced |= zone_advanced;
            }
            if !response.has_more {
                self.store
                    .record_provenance(&response.frontier, response.change_id)?;
                return Ok(Synced {
                    change_id: response.change_id,
                    delta_changes,
                });
            }
            if !advanced {
                anyhow::bail!("Scope reported more sync history without advancing the frontier");
            }
        }
    }

    pub(super) fn snapshot(&self) -> anyhow::Result<Snapshot> {
        snapshot(self.store, self.views, self.view)
    }

    pub(super) fn ensure_objects(
        &self,
        entries: &[UnionEntry],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        let mut wanted = BTreeMap::new();
        let mut sample_path = BTreeMap::new();
        for entry in missing(self.store, entries) {
            wanted
                .entry(entry.entry.object_id)
                .or_insert(entry.entry.size_bytes);
            sample_path
                .entry(entry.entry.object_id)
                .or_insert(&entry.entry.path);
        }
        for batch in want_batches(&wanted) {
            let requested = batch.iter().copied().collect::<BTreeSet<_>>();
            let objects = self.remote.objects(self.view, &batch)?;
            self.install_objects(
                objects
                    .iter()
                    .filter(|(id, _)| requested.contains(id))
                    .map(|(id, bytes)| (id, bytes.as_slice())),
                stats,
            )?;
            for id in &batch {
                if !self.store.has_object(id) {
                    let path = sample_path[id];
                    anyhow::bail!("Scope did not provide object {id} for {path}");
                }
            }
        }
        Ok(())
    }
}

pub(super) type Snapshot = (BTreeMap<ZoneId, u64>, Vec<UnionEntry>);

pub(super) fn needs_open(
    store: &NativeStore,
    views: &Views,
    view: &ViewId,
) -> anyhow::Result<bool> {
    let complete = views.is_full(view);
    let states = store.view_zone_states(views, view)?;
    Ok(states.values().any(|state| {
        state
            .as_ref()
            .is_none_or(|state| complete && !state.complete)
    }))
}

pub(super) fn snapshot(
    store: &NativeStore,
    views: &Views,
    view: &ViewId,
) -> anyhow::Result<Snapshot> {
    let _lock = store.lock_zones()?;
    let mut frontier = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for (zone, state) in store.view_zone_states(views, view)? {
        let Some(state) = state else {
            continue;
        };
        frontier.insert(zone.clone(), state.head_seq);
        manifests.insert(zone, state.manifest()?);
    }
    let entries =
        union_view_manifests(views, view, &manifests).context("compute the view union")?;
    Ok((frontier, entries))
}

pub(super) fn head_open_request() -> OpenRequest {
    OpenRequest {
        ref_name: MAIN_REF.to_string(),
        include_history: false,
    }
}

fn want_batches(wanted: &BTreeMap<ObjectId, u64>) -> Vec<Vec<ObjectId>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut bytes = 0_u64;
    for (id, size) in wanted {
        if !batch.is_empty()
            && (batch.len() == MAX_WANTED_OBJECTS || bytes.saturating_add(*size) > MAX_WANTED_BYTES)
        {
            batches.push(std::mem::take(&mut batch));
            bytes = 0;
        }
        batch.push(*id);
        bytes = bytes.saturating_add(*size);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

pub(super) fn missing<'a>(store: &NativeStore, entries: &'a [UnionEntry]) -> Vec<&'a UnionEntry> {
    entries
        .iter()
        .filter(|entry| !store.has_object(&entry.entry.object_id))
        .collect()
}
