use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeKind};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyEdgeKind, DependencyFinding,
        LabeledPath, anyone_mask, crossing_severity,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureColumn {
    pub id: ViewId,
    pub name: String,
    pub anyone: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureCell {
    pub source_label: ViewId,
    pub target_label: ViewId,
    pub edge_count: usize,
    pub crossing: bool,
    pub exposed_views: Vec<ViewId>,
    pub severity: Option<DependencyCrossingSeverity>,
    pub sample_edges: Vec<DependencyFinding>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureMatrix {
    pub commit_oid: String,
    pub views: Vec<ViewClosureColumn>,
    pub cells: Vec<ViewClosureCell>,
    pub total_confirmed_edges: usize,
    pub total_crossings: usize,
}

#[derive(Default)]
struct CellTally {
    edge_count: usize,
    exposed: u16,
    findings: Vec<DependencyFinding>,
}

impl DependencyGraph {
    pub fn view_closure_matrix(
        &self,
        config: &RepoConfig,
        max_samples_per_cell: usize,
    ) -> Result<ViewClosureMatrix, DependencyAnalysisError> {
        let views = config.views();
        let anyone = anyone_mask(views);
        let columns = views
            .iter()
            .map(|definition| ViewClosureColumn {
                id: definition.id.clone(),
                name: definition.name.clone(),
                anyone: views.is_anyone(&definition.id),
            })
            .collect::<Vec<_>>();
        let position = columns
            .iter()
            .enumerate()
            .map(|(index, column)| (&column.id, index))
            .collect::<HashMap<_, _>>();
        let pairs = self.confirmed_file_pairs();
        let mut labels = (0..self.nodes.len()).map(|_| None).collect::<Vec<_>>();
        for &(source, target) in &pairs {
            for node in [source, target] {
                if labels[node].is_none() {
                    labels[node] = Some(LabeledPath::new(config, &self.nodes[node].key)?);
                }
            }
        }
        let mut tallies = (0..columns.len() * columns.len())
            .map(|_| CellTally::default())
            .collect::<Vec<_>>();
        let mut total_confirmed_edges = 0;
        let mut total_crossings = 0;
        for (source, target) in pairs {
            let (Some(source_path), Some(target_path)) = (&labels[source], &labels[target]) else {
                continue;
            };
            let (Some(&row), Some(&column)) = (
                position.get(&source_path.label),
                position.get(&target_path.label),
            ) else {
                continue;
            };
            total_confirmed_edges += 1;
            let tally = &mut tallies[row * columns.len() + column];
            tally.edge_count += 1;
            let exposed = source_path.readers & !target_path.readers;
            if exposed == 0 {
                continue;
            }
            total_crossings += 1;
            tally.exposed |= exposed;
            tally.findings.push(DependencyFinding {
                source_path: self.nodes[source].key.clone(),
                target_path: self.nodes[target].key.clone(),
                source_label: source_path.label.clone(),
                target_label: target_path.label.clone(),
                exposed_views: views.views_in_mask(exposed).into_iter().cloned().collect(),
                severity: crossing_severity(exposed, anyone),
            });
        }
        let cells = tallies
            .into_iter()
            .enumerate()
            .map(|(index, mut tally)| {
                tally.findings.sort_by(|left, right| {
                    (left.severity, &left.source_path, &left.target_path).cmp(&(
                        right.severity,
                        &right.source_path,
                        &right.target_path,
                    ))
                });
                tally.findings.truncate(max_samples_per_cell);
                let crossing = tally.exposed != 0;
                ViewClosureCell {
                    source_label: columns[index / columns.len()].id.clone(),
                    target_label: columns[index % columns.len()].id.clone(),
                    edge_count: tally.edge_count,
                    crossing,
                    exposed_views: views
                        .views_in_mask(tally.exposed)
                        .into_iter()
                        .cloned()
                        .collect(),
                    severity: crossing.then(|| crossing_severity(tally.exposed, anyone)),
                    sample_edges: tally.findings,
                }
            })
            .collect();
        Ok(ViewClosureMatrix {
            commit_oid: self.commit_oid.clone(),
            views: columns,
            cells,
            total_confirmed_edges,
            total_crossings,
        })
    }

    pub(super) fn confirmed_file_pairs(&self) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        for (source, node) in self.nodes.iter().enumerate() {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            for target in self.confirmed_targets(source) {
                match self.nodes[target].kind {
                    DependencyNodeKind::File => pairs.push((source, target)),
                    DependencyNodeKind::Package => pairs.extend(
                        self.package_member_files(target)
                            .filter(|member| *member != source)
                            .map(|member| (source, member)),
                    ),
                    DependencyNodeKind::External => {}
                }
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }

    fn confirmed_targets(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.forward_range(node)
            .filter(|edge| self.forward_precisions[*edge] == DependencyEdgePrecision::Confirmed)
            .map(|edge| self.forward_targets[edge] as usize)
    }

    fn package_member_files(&self, package: usize) -> impl Iterator<Item = usize> + '_ {
        self.forward_range(package)
            .filter(|edge| {
                self.forward_kinds[*edge] == DependencyEdgeKind::PackageMember
                    && self.forward_precisions[*edge] == DependencyEdgePrecision::Confirmed
            })
            .map(|edge| self.forward_targets[edge] as usize)
            .filter(|member| self.nodes[*member].kind == DependencyNodeKind::File)
    }
}
