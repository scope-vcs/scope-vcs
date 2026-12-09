use super::{marker::CachedFile, paths::analyzer_path, scan::LocalChange};
use scope_domain::{
    dependency_analysis::AnalyzerOutput,
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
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

pub(super) fn dependency_leaks(
    output: &AnalyzerOutput,
    files: &[CachedFile],
    changes: &[LocalChange],
    config: &RepoConfig,
) -> Vec<DependencyLeak> {
    let mut zones = files
        .iter()
        .map(|file| (file.path.clone(), file.zone.clone()))
        .collect::<BTreeMap<_, _>>();
    for change in changes {
        zones.insert(change.path.clone(), change.zone.clone());
    }
    let zone_of = |path: &ScopePath| {
        zones
            .get(path)
            .cloned()
            .unwrap_or_else(|| config.label_for_path(path))
    };
    let views = config.views();
    let mut leaks = output
        .edges
        .iter()
        .filter_map(|edge| {
            let importer = analyzer_path(&edge.source_path)?;
            let target = analyzer_path(&edge.target_path)?;
            let importer_zone = zone_of(&importer);
            let target_zone = zone_of(&target);
            let leaked =
                views.zone_reader_mask(&importer_zone) & !views.zone_reader_mask(&target_zone);
            (leaked != 0).then(|| DependencyLeak {
                importer,
                importer_zone,
                target,
                target_zone,
                leaked_views: views.views_in_mask(leaked).into_iter().cloned().collect(),
            })
        })
        .collect::<Vec<_>>();
    leaks.sort_by(|left, right| {
        (&left.importer, &left.target).cmp(&(&right.importer, &right.target))
    });
    leaks.dedup();
    leaks
}
