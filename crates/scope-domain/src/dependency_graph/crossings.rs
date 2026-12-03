use super::{DependencyGraph, DependencyNodeCoverage, DependencyNodeKind};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding, DependencyReport,
        LabeledPath, anyone_mask, crossing_severity,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use std::collections::BTreeSet;

type FindingKey<'a> = (
    DependencyCrossingSeverity,
    &'a str,
    &'a str,
    &'a ViewId,
    &'a ViewId,
    &'a [ViewId],
);

impl DependencyGraph {
    pub fn dependency_report(
        &self,
        analyzer_version: &str,
        config: &RepoConfig,
    ) -> Result<DependencyReport, DependencyAnalysisError> {
        let findings = self.crossing_findings(config)?;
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
            affected_source_count: findings
                .iter()
                .map(|finding| finding.source_path.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
            anyone_crossing_count: anyone_count(&findings),
            findings,
        })
    }

    pub fn crossing_findings(
        &self,
        config: &RepoConfig,
    ) -> Result<Vec<DependencyFinding>, DependencyAnalysisError> {
        let views = config.views();
        let anyone = anyone_mask(views);
        let pairs = self.confirmed_file_pairs();
        let mut labels = (0..self.nodes.len()).map(|_| None).collect::<Vec<_>>();
        let mut findings = Vec::new();
        for (source, target) in pairs {
            for node in [source, target] {
                if labels[node].is_none() {
                    labels[node] = Some(LabeledPath::new(config, &self.nodes[node].key)?);
                }
            }
            let (Some(source_path), Some(target_path)) = (&labels[source], &labels[target]) else {
                continue;
            };
            let exposed = source_path.readers & !target_path.readers;
            if exposed == 0 {
                continue;
            }
            findings.push(DependencyFinding {
                source_path: self.nodes[source].key.clone(),
                target_path: self.nodes[target].key.clone(),
                source_label: source_path.label.clone(),
                target_label: target_path.label.clone(),
                exposed_views: views.views_in_mask(exposed).into_iter().cloned().collect(),
                severity: crossing_severity(exposed, anyone),
            });
        }
        sort_findings(&mut findings);
        Ok(findings)
    }
}

pub(super) fn sort_findings(findings: &mut [DependencyFinding]) {
    findings.sort_by(|left, right| finding_key(left).cmp(&finding_key(right)));
}

pub(super) fn findings_missing_from(
    findings: &[DependencyFinding],
    reference: &[DependencyFinding],
) -> Vec<DependencyFinding> {
    let known = reference.iter().map(finding_key).collect::<BTreeSet<_>>();
    let mut missing = findings
        .iter()
        .filter(|finding| !known.contains(&finding_key(finding)))
        .cloned()
        .collect::<Vec<_>>();
    sort_findings(&mut missing);
    missing
}

pub(super) fn anyone_count(findings: &[DependencyFinding]) -> usize {
    findings
        .iter()
        .filter(|finding| finding.severity == DependencyCrossingSeverity::Anyone)
        .count()
}

fn finding_key(finding: &DependencyFinding) -> FindingKey<'_> {
    (
        finding.severity,
        finding.source_path.as_str(),
        finding.target_path.as_str(),
        &finding.source_label,
        &finding.target_label,
        finding.exposed_views.as_slice(),
    )
}
