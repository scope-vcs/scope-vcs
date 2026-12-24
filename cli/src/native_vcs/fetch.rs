use super::{
    client::NativeRemote,
    marker::WorkspaceMarker,
    store::{NativeStore, ZoneState},
};
use anyhow::Context;
use scope_domain::views::{ViewId, Views, ZoneId};
use scope_vcs::{
    ChangeId, DeltaOp, HashDomain, MAIN_REF, ObjectId, OpenRequest, OpenResponse,
    PublishedSlabDescriptor, SyncCheckout, SyncRequest, SyncResponse, UnionEntry, WireObject,
    ZoneManifest, union_view_manifests,
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_WANTED_OBJECTS: usize = 4096;
const MAX_WANTED_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct ViewDefinitionsChanged;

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
    pub frontier: BTreeMap<ZoneId, u64>,
    pub policy_digest: Option<String>,
    pub delta_changes: BTreeSet<ChangeId>,
}

impl Synced {
    pub(super) fn set_marker(self, marker: &mut WorkspaceMarker) {
        marker.frontier = self.frontier;
        marker.change_id = self.change_id;
        marker.policy_digest = self.policy_digest;
    }

    pub(super) fn opened(response: OpenResponse) -> Self {
        Self {
            frontier: response
                .zones
                .into_iter()
                .map(|zone| (zone.zone, zone.head_seq))
                .collect(),
            change_id: response.change_id,
            policy_digest: response.policy_digest,
            delta_changes: BTreeSet::new(),
        }
    }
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

    pub(super) fn open(
        &self,
        stats: &mut FetchStats,
        expected_policy: Option<&str>,
    ) -> anyhow::Result<Synced> {
        let response = self.remote.open(self.view, &head_open_request())?;
        if expected_policy.is_some() && response.policy_digest.as_deref() != expected_policy {
            anyhow::bail!(
                "repository visibility policy changed; clone again with scope clone --native"
            );
        }
        self.install_open(&response)?;
        self.fetch_slabs(&response.published_slabs, stats)?;
        Ok(Synced::opened(response))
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
        self.store
            .check_incarnation(response.incarnation_id.as_deref())?;
        if response.repo_id != self.store.repo_id || &response.view != self.view {
            anyhow::bail!("Scope returned a different repository or view during checkout");
        }
        self.check_view_zones(response.zones.iter().map(|summary| &summary.zone))?;
        let mut states = BTreeMap::new();
        for summary in &response.zones {
            let manifest = match (
                summary.manifest_id,
                response.inline_manifests.get(&summary.zone),
            ) {
                (Some(id), Some(bytes)) if ObjectId::hash(HashDomain::Manifest, bytes) == id => {
                    ZoneManifest::decode_canonical(bytes)
                        .with_context(|| format!("decode zone {} manifest", summary.zone))?
                }
                (None, None) => ZoneManifest::empty(),
                _ => anyhow::bail!(
                    "zone {} manifest is missing or does not match its hash",
                    summary.zone
                ),
            };
            let change = if response.zones.len() == 1 {
                response.change_id
            } else {
                None
            };
            let state =
                ZoneState::from_manifest(summary.head_seq, self.complete(), manifest, change);
            if states.insert(summary.zone.clone(), state).is_some() {
                anyhow::bail!("Scope repeated zone {} during checkout", summary.zone);
            }
        }
        self.install_states(
            states,
            response.change_id,
            response.policy_digest.as_deref(),
        )
    }

    fn install_states(
        &self,
        states: BTreeMap<ZoneId, ZoneState>,
        change_id: Option<ChangeId>,
        policy_digest: Option<&str>,
    ) -> anyhow::Result<()> {
        let lock = self.store.lock_zones()?;
        let mut writes = Vec::new();
        let mut frontier = BTreeMap::new();
        for (zone, mut state) in states {
            let current = self.store.zone_state(&zone)?;
            if current
                .as_ref()
                .is_some_and(|cached| cached.head_seq > state.head_seq)
            {
                anyhow::bail!("zone {zone} advanced in the shared cache during checkout; retry");
            }
            frontier.insert(zone.clone(), state.head_seq);
            if ZoneState::should_replace_with(current.as_ref(), state.head_seq, state.complete) {
                if let Some(cached) = current.filter(|cached| cached.head_seq == state.head_seq) {
                    state.last_change_id = state.last_change_id.or(cached.last_change_id);
                }
                writes.push((zone, state));
            } else if let Some(cached) = current {
                let visible =
                    |entry: &&scope_vcs::ZoneEntry| self.views.shows(self.view, &entry.path, &zone);
                if cached
                    .entries
                    .iter()
                    .filter(visible)
                    .ne(state.entries.iter().filter(visible))
                {
                    anyhow::bail!(
                        "cached files disagree with the manifest for zone {zone}; clone again into a fresh store"
                    );
                }
            }
        }
        for (zone, state) in writes {
            self.store.write_zone_state(&zone, &state)?;
        }
        self.store
            .record_locked(&lock, &frontier, change_id, policy_digest)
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

    fn missing_delta_objects(&self, response: &SyncResponse) -> BTreeMap<ObjectId, u64> {
        response
            .deltas
            .values()
            .flatten()
            .flat_map(|delta| &delta.ops)
            .filter_map(|op| match op {
                DeltaOp::Upsert {
                    object_id,
                    size_bytes,
                    ..
                } => Some((*object_id, *size_bytes)),
                DeltaOp::Delete { .. } => None,
            })
            .filter(|(id, _)| !self.store.has_object(id))
            .collect()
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

    pub(super) fn sync(
        &self,
        stats: &mut FetchStats,
        marker: &WorkspaceMarker,
    ) -> anyhow::Result<Synced> {
        if self.needs_open()? {
            return self.open(stats, marker.policy_digest.as_deref());
        }
        let checkout = marker
            .incarnation_id
            .as_ref()
            .zip(marker.policy_digest.as_ref())
            .map(|(incarnation, policy)| SyncCheckout {
                incarnation_id: incarnation.clone(),
                policy_digest: policy.clone(),
                frontier: marker.frontier.clone(),
            });
        let mut states = {
            let _lock = self.store.lock_zones()?;
            self.store
                .view_zone_states(self.views, self.view)?
                .into_iter()
                .map(|(zone, state)| {
                    let state = state.unwrap_or_else(|| ZoneState {
                        complete: self.complete(),
                        ..ZoneState::default()
                    });
                    if self.complete() && !state.complete {
                        anyhow::bail!("zone {zone} changed in the shared cache; retry checkout");
                    }
                    Ok((zone, state))
                })
                .collect::<anyhow::Result<BTreeMap<_, _>>>()?
        };
        let mut delta_changes = BTreeSet::new();
        let mut snapshot_id = None;
        let mut policy_digest = None;
        loop {
            let frontier = states
                .iter()
                .map(|(zone, state)| (zone.clone(), state.head_seq))
                .collect::<BTreeMap<_, _>>();
            let response = self.remote.sync(
                self.view,
                &SyncRequest {
                    snapshot_id: snapshot_id.clone(),
                    checkout: checkout.clone(),
                    ref_name: MAIN_REF.to_string(),
                    frontier: frontier.clone(),
                    include_objects: true,
                },
            )?;
            self.store
                .check_incarnation(response.incarnation_id.as_deref())?;
            self.check_view_zones(response.frontier.keys())?;
            if snapshot_id.is_some()
                && (snapshot_id != response.snapshot_id || policy_digest != response.policy_digest)
            {
                anyhow::bail!("Scope changed snapshots during sync; retry");
            }
            if response.refresh_required {
                let Some(checkout) = &checkout else {
                    anyhow::bail!(
                        "this checkout requires a fresh snapshot; run scope workspace sync"
                    );
                };
                if response.policy_digest.as_ref() != Some(&checkout.policy_digest)
                    || response.incarnation_id.as_ref() != Some(&checkout.incarnation_id)
                {
                    anyhow::bail!(
                        "repository policy or incarnation changed; clone again with scope clone --native"
                    );
                }
                return self.open(stats, Some(&checkout.policy_digest));
            }
            self.install_wire_objects(&response.objects, stats)?;
            if slabs_beat_objects(
                &self.missing_delta_objects(&response),
                &response.published_slabs,
            ) {
                self.fetch_slabs(&response.published_slabs, stats)?;
            }
            for (zone, state) in &mut states {
                if let Some(deltas) = response.deltas.get(zone) {
                    for delta in deltas {
                        state.apply(delta, self.complete())?;
                        delta_changes.insert(delta.change_id);
                    }
                }
                if state.head_seq != response.frontier[zone] {
                    anyhow::bail!("Scope sent an incomplete delta chain for zone {zone}");
                }
            }
            if !response.has_more {
                self.install_states(
                    states,
                    response.change_id,
                    response.policy_digest.as_deref(),
                )?;
                return Ok(Synced {
                    change_id: response.change_id,
                    frontier: response.frontier,
                    policy_digest: response.policy_digest,
                    delta_changes,
                });
            }
            if response.frontier == frontier {
                anyhow::bail!("Scope reported more sync history without advancing the frontier");
            }
            if response.snapshot_id.is_none() {
                anyhow::bail!(
                    "Scope did not identify the sync snapshot; retry with an updated server"
                );
            }
            snapshot_id = response.snapshot_id;
            policy_digest = response.policy_digest;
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
            anyhow::bail!("zone {zone} is missing from the shared cache; retry checkout");
        };
        if views.is_full(view) && !state.complete {
            anyhow::bail!("zone {zone} changed in the shared cache; retry checkout");
        }
        frontier.insert(zone.clone(), state.head_seq);
        manifests.insert(zone, state.manifest()?);
    }
    let entries =
        union_view_manifests(views, view, &manifests).context("compute the view union")?;
    Ok((frontier, entries))
}

pub(super) fn head_open_request() -> OpenRequest {
    OpenRequest::head(false)
}

fn slabs_beat_objects(
    missing: &BTreeMap<ObjectId, u64>,
    slabs: &[PublishedSlabDescriptor],
) -> bool {
    let missing_bytes = missing.values().copied().fold(0, u64::saturating_add);
    let slab_bytes = slabs
        .iter()
        .map(|slab| slab.compressed_bytes)
        .fold(0, u64::saturating_add);
    let saves_requests = want_batches(missing).len() > slabs.len();
    let mostly_missing = missing_bytes >= slab_bytes;
    saves_requests && mostly_missing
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
