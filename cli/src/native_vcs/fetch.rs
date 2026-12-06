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

    pub(super) fn open(
        &self,
        include_history: bool,
        stats: &mut FetchStats,
    ) -> anyhow::Result<OpenResponse> {
        let response = self.remote.open(
            self.view,
            &OpenRequest {
                ref_name: MAIN_REF.to_string(),
                include_history,
            },
        )?;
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
        for summary in &response.zones {
            let current = self.store.zone_state(&summary.zone)?;
            if !ZoneState::should_replace_with(current.as_ref(), summary.head_seq, self.complete())
            {
                continue;
            }
            let manifest = match (
                summary.manifest_id,
                response.inline_manifests.get(&summary.zone),
            ) {
                (Some(id), Some(bytes)) => {
                    if ObjectId::hash(HashDomain::Manifest, bytes) != id {
                        anyhow::bail!("zone {} manifest does not match its hash", summary.zone);
                    }
                    ZoneManifest::decode_canonical(bytes)
                        .with_context(|| format!("decode zone {} manifest", summary.zone))?
                }
                (None, _) => ZoneManifest::empty(),
                (Some(_), None) => {
                    anyhow::bail!("Scope did not send the {} zone manifest", summary.zone)
                }
            };
            let state = ZoneState::from_manifest(summary.head_seq, self.complete(), manifest);
            self.store.write_zone_state(&summary.zone, &state)?;
        }
        Ok(())
    }

    pub(super) fn fetch_slabs(
        &self,
        slabs: &[PublishedSlabDescriptor],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        for slab in slabs {
            let response = self.remote.slab(self.view, &slab.zone, &slab.slab_id)?;
            stats.slabs_fetched += 1;
            self.install_objects(&response.objects, stats)?;
        }
        Ok(())
    }

    pub(super) fn install_objects(
        &self,
        objects: &[WireObject],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        for object in objects {
            stats.objects_received += 1;
            if self.store.put_object(&object.id, &object.bytes)? {
                stats.objects_stored += 1;
            }
        }
        Ok(())
    }

    pub(super) fn needs_open(&self) -> anyhow::Result<bool> {
        let states = self.store.view_zone_states(self.views, self.view)?;
        Ok(states.values().any(|state| {
            state
                .as_ref()
                .is_none_or(|state| self.complete() && !state.complete)
        }))
    }

    pub(super) fn sync(&self, stats: &mut FetchStats) -> anyhow::Result<Synced> {
        let frontier = self.store.frontier(self.views, self.view)?;
        let response = self.remote.sync(
            self.view,
            &SyncRequest {
                ref_name: MAIN_REF.to_string(),
                frontier: frontier.clone(),
                include_objects: true,
            },
        )?;
        self.check_view_zones(response.frontier.keys())?;
        self.install_objects(&response.objects, stats)?;
        self.fetch_slabs(&response.published_slabs, stats)?;
        for (zone, head) in &response.frontier {
            let mut state = self.store.zone_state(zone)?.unwrap_or(ZoneState {
                complete: self.complete(),
                ..ZoneState::default()
            });
            if state.head_seq != frontier.get(zone).copied().unwrap_or(0) {
                anyhow::bail!("zone {zone} changed locally during sync; run it again");
            }
            for delta in response.deltas.get(zone).into_iter().flatten() {
                state.apply(delta, self.complete())?;
            }
            if state.head_seq != *head {
                anyhow::bail!("Scope sent an incomplete delta chain for zone {zone}");
            }
            self.store.write_zone_state(zone, &state)?;
        }
        Ok(Synced {
            change_id: response.change_id,
            delta_changes: response
                .deltas
                .values()
                .flatten()
                .map(|delta| delta.change_id)
                .collect(),
        })
    }

    pub(super) fn snapshot(&self) -> anyhow::Result<(BTreeMap<ZoneId, u64>, Vec<UnionEntry>)> {
        let mut frontier = BTreeMap::new();
        let mut manifests = BTreeMap::new();
        for (zone, state) in self.store.view_zone_states(self.views, self.view)? {
            let Some(state) = state else {
                continue;
            };
            frontier.insert(zone.clone(), state.head_seq);
            manifests.insert(zone, state.manifest()?);
        }
        let entries = union_view_manifests(self.views, self.view, &manifests)
            .context("compute the view union")?;
        Ok((frontier, entries))
    }

    pub(super) fn ensure_objects(
        &self,
        entries: &[UnionEntry],
        stats: &mut FetchStats,
    ) -> anyhow::Result<()> {
        let missing_zones = missing(self.store, entries)
            .into_iter()
            .map(|entry| entry.zone.clone())
            .collect::<BTreeSet<ZoneId>>();
        if missing_zones.is_empty() {
            return Ok(());
        }
        let frontier = self
            .store
            .frontier(self.views, self.view)?
            .into_iter()
            .filter(|(zone, _)| !missing_zones.contains(zone))
            .collect::<BTreeMap<_, _>>();
        let response = self.remote.sync(
            self.view,
            &SyncRequest {
                ref_name: MAIN_REF.to_string(),
                frontier,
                include_objects: true,
            },
        )?;
        self.check_view_zones(response.frontier.keys())?;
        self.install_objects(&response.objects, stats)?;
        self.fetch_slabs(&response.published_slabs, stats)?;
        if let Some(entry) = missing(self.store, entries).first() {
            anyhow::bail!(
                "Scope did not provide object {} for {}",
                entry.entry.object_id,
                entry.entry.path
            );
        }
        Ok(())
    }
}

pub(super) fn missing<'a>(store: &NativeStore, entries: &'a [UnionEntry]) -> Vec<&'a UnionEntry> {
    entries
        .iter()
        .filter(|entry| !store.has_object(&entry.entry.object_id))
        .collect()
}
