use super::{
    DependencyGraph, DependencyNodeCoverage, DependencyNodeKind,
    pairs::{FilePairs, Presence},
};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding, DependencyReport,
        LabeledPath, anyone_mask, crossing_severity,
    },
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{Views, ZoneId},
};
use serde::{Deserialize, Serialize};

pub const MAX_DEPENDENCY_FINDINGS: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyCrossings {
    pub crossing_count: usize,
    pub anyone_crossing_count: usize,
    pub affected_source_count: usize,
    pub findings: Vec<DependencyFinding>,
}

impl DependencyGraph {
    pub fn dependency_report(
        &self,
        analyzer_version: &str,
        config: &RepoConfig,
    ) -> Result<DependencyReport, DependencyAnalysisError> {
        let crossings = self.crossings(config, MAX_DEPENDENCY_FINDINGS)?;
        Ok(DependencyReport {
            commit_oid: self.commit_oid.clone(),
            analyzer_version: analyzer_version.to_string(),
            analyzed_file_count: self.analyzed_files().count(),
            unsupported_files: self
                .nodes
                .iter()
                .filter(|node| {
                    node.kind == DependencyNodeKind::File
                        && node.coverage == DependencyNodeCoverage::Unsupported
                })
                .map(|node| node.key.clone())
                .collect(),
            gaps: self.gaps.clone(),
            findings: crossings.findings,
            crossing_count: crossings.crossing_count,
            affected_source_count: crossings.affected_source_count,
            anyone_crossing_count: crossings.anyone_crossing_count,
        })
    }

    pub fn crossings(
        &self,
        config: &RepoConfig,
        max_findings: usize,
    ) -> Result<DependencyCrossings, DependencyAnalysisError> {
        self.crossings_by_zone(
            config.views(),
            |path| config.label_for_path(path),
            max_findings,
        )
    }

    pub fn crossings_by_zone(
        &self,
        views: &Views,
        zone_of: impl Fn(&ScopePath) -> ZoneId,
        max_findings: usize,
    ) -> Result<DependencyCrossings, DependencyAnalysisError> {
        let crossing = CrossingRule::new(views);
        let (pairs, labels) = self.labeled_pairs(views, zone_of)?;
        let mut crossing_count = 0;
        let mut anyone_crossing_count = 0;
        let mut affected_source_count = 0;
        pairs.for_each_source(|source, tallies| {
            let source = &labels[pairs.class(source)];
            let mut affected = false;
            for tally in tallies {
                if let Some(severity) = crossing.severity(source, &labels[tally.class]) {
                    affected = true;
                    crossing_count += tally.count;
                    if severity == DependencyCrossingSeverity::Anyone {
                        anyone_crossing_count += tally.count;
                    }
                }
            }
            affected_source_count += usize::from(affected);
        });
        let findings = ordered_findings(
            &pairs,
            |source, target, _| crossing.severity(&labels[source], &labels[target]),
            max_findings,
            |source, target| {
                crossing.finding(
                    &pairs,
                    (source, &labels[pairs.class(source)]),
                    (target, &labels[pairs.class(target)]),
                )
            },
        );
        Ok(DependencyCrossings {
            crossing_count,
            anyone_crossing_count,
            affected_source_count,
            findings,
        })
    }
}

impl DependencyGraph {
    pub(super) fn labeled_pairs(
        &self,
        views: &Views,
        zone_of: impl Fn(&ScopePath) -> ZoneId,
    ) -> Result<(FilePairs<'_>, Vec<LabeledPath>), DependencyAnalysisError> {
        let mut labels = Vec::new();
        let pairs = FilePairs::new(&[self], |path| {
            Ok::<_, DependencyAnalysisError>(intern(
                &mut labels,
                LabeledPath::in_zone(views, path, &zone_of)?,
            ))
        })?;
        Ok((pairs, labels))
    }
}

pub(super) struct CrossingRule<'a> {
    views: &'a Views,
    anyone: u64,
}

impl<'a> CrossingRule<'a> {
    pub(super) fn new(views: &'a Views) -> Self {
        Self {
            views,
            anyone: anyone_mask(views),
        }
    }

    pub(super) fn severity(
        &self,
        source: &LabeledPath,
        target: &LabeledPath,
    ) -> Option<DependencyCrossingSeverity> {
        let exposed = exposed(source, target);
        (exposed != 0).then(|| crossing_severity(exposed, self.anyone))
    }

    pub(super) fn severity_of_mask(&self, exposed: u64) -> DependencyCrossingSeverity {
        crossing_severity(exposed, self.anyone)
    }

    pub(super) fn finding(
        &self,
        pairs: &FilePairs<'_>,
        (source, source_label): (usize, &LabeledPath),
        (target, target_label): (usize, &LabeledPath),
    ) -> DependencyFinding {
        let exposed = exposed(source_label, target_label);
        DependencyFinding {
            source_path: pairs.path(source).to_string(),
            target_path: pairs.path(target).to_string(),
            source_label: source_label.label.clone(),
            target_label: target_label.label.clone(),
            exposed_views: self
                .views
                .views_in_mask(exposed)
                .into_iter()
                .cloned()
                .collect(),
            severity: crossing_severity(exposed, self.anyone),
        }
    }
}

pub(super) fn ordered_findings(
    pairs: &FilePairs<'_>,
    select: impl Fn(usize, usize, Presence) -> Option<DependencyCrossingSeverity>,
    limit: usize,
    finding: impl Fn(usize, usize) -> DependencyFinding,
) -> Vec<DependencyFinding> {
    let mut sampled = pairs.sampled(2, limit, |source, target, presence| {
        select(source, target, presence).map(severity_rank)
    });
    let mut findings = std::mem::take(&mut sampled[0]);
    findings.append(&mut sampled[1]);
    findings.truncate(limit);
    findings
        .into_iter()
        .map(|(source, target)| finding(source, target))
        .collect()
}

pub(super) fn severity_rank(severity: DependencyCrossingSeverity) -> usize {
    match severity {
        DependencyCrossingSeverity::Anyone => 0,
        DependencyCrossingSeverity::Assigned => 1,
    }
}

pub(super) fn intern<T: PartialEq>(values: &mut Vec<T>, value: T) -> usize {
    match values.iter().position(|known| *known == value) {
        Some(index) => index,
        None => {
            values.push(value);
            values.len() - 1
        }
    }
}

pub(super) fn exposed(source: &LabeledPath, target: &LabeledPath) -> u64 {
    source.readers & !target.readers
}
