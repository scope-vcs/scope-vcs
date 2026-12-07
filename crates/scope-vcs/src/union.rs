use crate::{
    error::VcsError,
    manifest::{ZoneEntry, ZoneManifest},
};
use scope_domain::{
    policy::ScopePath,
    views::{ViewId, Views, ZoneId},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashSet},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnionEntry {
    pub zone: ZoneId,
    pub entry: ZoneEntry,
}

impl UnionEntry {
    pub fn path(&self) -> &ScopePath {
        &self.entry.path
    }
}

pub fn union_view_manifests(
    views: &Views,
    view: &ViewId,
    zone_manifests: &BTreeMap<ZoneId, ZoneManifest>,
) -> Result<Vec<UnionEntry>, VcsError> {
    if views.get(view).is_none() {
        return Err(VcsError::UnknownView(view.to_string()));
    }
    let sources = zone_manifests.iter().collect::<Vec<_>>();
    let mut heap = BinaryHeap::with_capacity(sources.len());
    for (source, (_, manifest)) in sources.iter().enumerate() {
        if let Some(first) = manifest.entries().first() {
            heap.push(Reverse((&first.path, source, 0_usize)));
        }
    }
    let all_paths = sources
        .iter()
        .flat_map(|(_, manifest)| manifest.entries())
        .map(|entry| entry.path.as_str())
        .collect::<HashSet<_>>();
    let mut visible = Vec::new();
    let mut previous: Option<&ScopePath> = None;
    while let Some(Reverse((path, source, position))) = heap.pop() {
        if previous == Some(path) {
            return Err(VcsError::OverlappingPath(path.clone()));
        }
        if has_file_ancestor(path, &all_paths) {
            return Err(VcsError::OverlappingPath(path.clone()));
        }
        previous = Some(path);
        let (zone, manifest) = sources[source];
        let entry = &manifest.entries()[position];
        if views.shows(view, path, zone) {
            visible.push(UnionEntry {
                zone: zone.clone(),
                entry: entry.clone(),
            });
        }
        if let Some(next) = manifest.entries().get(position + 1) {
            heap.push(Reverse((&next.path, source, position + 1)));
        }
    }
    Ok(visible)
}

fn has_file_ancestor(path: &ScopePath, all_paths: &HashSet<&str>) -> bool {
    let raw = path.as_str();
    raw.match_indices('/')
        .filter(|(index, _)| *index > 0)
        .any(|(index, _)| all_paths.contains(&raw[..index]))
}
