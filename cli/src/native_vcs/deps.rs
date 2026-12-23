use super::{
    marker::CachedFile,
    paths::analyzer_path,
    scan::{ChangeKind, LocalChange},
};
use scope_dependency_analyzer::{
    SnapshotManifest, SnapshotManifestEntry, is_snapshot_manifest_path,
};
use scope_domain::{
    dependency_analysis::{DependencyAnalysisError, is_snapshot_materialized_input},
    dependency_graph::{DependencyGraph, MAX_DEPENDENCY_FINDINGS},
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::FileMode;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct DependencyLeak {
    pub importer: ScopePath,
    pub importer_zone: ZoneId,
    pub target: ScopePath,
    pub target_zone: ZoneId,
    pub leaked_views: Vec<ViewId>,
}

#[derive(Debug, Default)]
pub(super) struct DependencyLeaks {
    pub count: usize,
    pub leaks: Vec<DependencyLeak>,
}

pub(super) fn workspace_manifest(
    files: &[CachedFile],
    changes: &[LocalChange],
) -> SnapshotManifest {
    let mut present = files
        .iter()
        .map(|file| (&file.path, (file.size_bytes, file.mode)))
        .collect::<BTreeMap<_, _>>();
    for change in changes {
        match (change.status, change.content) {
            (ChangeKind::Added | ChangeKind::Modified, Some(content)) => {
                present.insert(&change.path, (content.size_bytes, content.mode));
            }
            (ChangeKind::Deleted, _) | (ChangeKind::Added | ChangeKind::Modified, None) => {
                present.remove(&change.path);
            }
        }
    }
    SnapshotManifest {
        files: present
            .into_iter()
            .filter(|(_, (_, mode))| *mode != FileMode::Symlink)
            .map(|(path, (size_bytes, _))| (path.as_str().trim_start_matches('/'), size_bytes))
            .filter(|(path, _)| is_snapshot_manifest_path(path))
            .map(|(path, size_bytes)| SnapshotManifestEntry {
                path: path.to_owned(),
                size_bytes,
                materialized: is_snapshot_materialized_input(path, size_bytes),
            })
            .collect(),
    }
}

pub(super) fn dependency_leaks(
    graph: &DependencyGraph,
    files: &[CachedFile],
    changes: &[LocalChange],
    config: &RepoConfig,
) -> Result<DependencyLeaks, DependencyAnalysisError> {
    let mut zones = files
        .iter()
        .map(|file| (&file.path, &file.zone))
        .collect::<BTreeMap<_, _>>();
    zones.extend(changes.iter().map(|change| (&change.path, &change.zone)));
    let crossings = graph.crossings_by_zone(
        config.views(),
        |path| {
            zones
                .get(path)
                .map_or_else(|| config.label_for_path(path), |zone| (*zone).clone())
        },
        MAX_DEPENDENCY_FINDINGS,
    )?;
    let mut leaks = crossings
        .findings
        .into_iter()
        .filter_map(|finding| {
            Some(DependencyLeak {
                importer: analyzer_path(&finding.source_path)?,
                importer_zone: finding.source_label,
                target: analyzer_path(&finding.target_path)?,
                target_zone: finding.target_label,
                leaked_views: finding.exposed_views,
            })
        })
        .collect::<Vec<_>>();
    leaks.sort_by(|left, right| {
        (&left.importer, &left.target).cmp(&(&right.importer, &right.target))
    });
    Ok(DependencyLeaks {
        count: crossings.crossing_count,
        leaks,
    })
}
