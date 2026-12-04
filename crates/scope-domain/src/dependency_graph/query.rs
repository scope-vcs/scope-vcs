use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeCoverage, DependencyNodeKind};
use crate::dependency_analysis::{DependencyEdgeKind, DependencyGap};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const REPOSITORY_GAP_PATH: &str = ".";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyNeighbor {
    pub key: String,
    pub node_kind: DependencyNodeKind,
    pub edge_kind: DependencyEdgeKind,
    pub precision: DependencyEdgePrecision,
    pub coverage: DependencyNodeCoverage,
    pub language: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlastRadiusEntry {
    pub key: String,
    pub node_kind: DependencyNodeKind,
    pub depth: usize,
    pub via_precision: DependencyEdgePrecision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlastRadius {
    pub entries: Vec<BlastRadiusEntry>,
    pub truncated: bool,
    pub total_visited: usize,
    pub max_depth: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileDependencyMap {
    pub path: String,
    pub coverage: DependencyNodeCoverage,
    pub language: Option<String>,
    pub direct_dependencies: Vec<DependencyNeighbor>,
    pub direct_dependents: Vec<DependencyNeighbor>,
    pub blast_radius: BlastRadius,
    pub gaps: Vec<DependencyGap>,
}

impl DependencyGraph {
    pub fn direct_dependencies(&self, path: &str) -> Option<Vec<DependencyNeighbor>> {
        let node = self.node_index(DependencyNodeKind::File, path)?;
        Some(self.forward_neighbors(node))
    }

    pub fn direct_dependents(&self, path: &str) -> Option<Vec<DependencyNeighbor>> {
        let node = self.node_index(DependencyNodeKind::File, path)?;
        Some(self.reverse_neighbors(node))
    }

    pub fn blast_radius(
        &self,
        path: &str,
        max_depth: usize,
        max_nodes: usize,
    ) -> Option<BlastRadius> {
        let node = self.node_index(DependencyNodeKind::File, path)?;
        Some(self.blast_radius_from(node, max_depth, max_nodes))
    }

    pub fn file_map(
        &self,
        path: &str,
        max_depth: usize,
        max_nodes: usize,
    ) -> Option<FileDependencyMap> {
        let node = self.node_index(DependencyNodeKind::File, path)?;
        let file = &self.nodes[node];
        Some(FileDependencyMap {
            path: file.key.clone(),
            coverage: file.coverage,
            language: file.language.clone(),
            direct_dependencies: self.forward_neighbors(node),
            direct_dependents: self.reverse_neighbors(node),
            blast_radius: self.blast_radius_from(node, max_depth, max_nodes),
            gaps: self
                .gaps
                .iter()
                .filter(|gap| gap.path == path || gap.path == REPOSITORY_GAP_PATH)
                .cloned()
                .collect(),
        })
    }

    fn forward_neighbors(&self, node: usize) -> Vec<DependencyNeighbor> {
        self.forward_range(node)
            .map(|edge| {
                self.neighbor(
                    self.forward_targets[edge],
                    self.forward_kinds[edge],
                    self.forward_precisions[edge],
                )
            })
            .collect()
    }

    fn reverse_neighbors(&self, node: usize) -> Vec<DependencyNeighbor> {
        self.reverse_range(node)
            .map(|edge| {
                self.neighbor(
                    self.reverse_targets[edge],
                    self.reverse_kinds[edge],
                    self.reverse_precisions[edge],
                )
            })
            .collect()
    }

    fn neighbor(
        &self,
        node: u32,
        edge_kind: DependencyEdgeKind,
        precision: DependencyEdgePrecision,
    ) -> DependencyNeighbor {
        let node = &self.nodes[node as usize];
        DependencyNeighbor {
            key: node.key.clone(),
            node_kind: node.kind,
            edge_kind,
            precision,
            coverage: node.coverage,
            language: node.language.clone(),
        }
    }

    fn blast_radius_from(&self, start: usize, max_depth: usize, max_nodes: usize) -> BlastRadius {
        let mut visited_files = vec![false; self.nodes.len()];
        let mut package_precision = vec![None::<DependencyEdgePrecision>; self.nodes.len()];
        visited_files[start] = true;
        let mut frontier = vec![(start, DependencyEdgePrecision::Confirmed)];
        let mut entries = Vec::new();
        let mut total_visited = 0;
        let mut depth = 0;
        while !frontier.is_empty() && depth < max_depth {
            depth += 1;
            let mut reached = BTreeMap::<usize, DependencyEdgePrecision>::new();
            let mut pending = frontier;
            while let Some((node, path_precision)) = pending.pop() {
                for edge in self.reverse_range(node) {
                    let dependent = self.reverse_targets[edge] as usize;
                    let precision = path_precision.max(self.reverse_precisions[edge]);
                    match self.nodes[dependent].kind {
                        DependencyNodeKind::File => {
                            if visited_files[dependent] {
                                continue;
                            }
                            reached
                                .entry(dependent)
                                .and_modify(|best| *best = (*best).min(precision))
                                .or_insert(precision);
                        }
                        DependencyNodeKind::Package => {
                            if package_precision[dependent].is_some_and(|best| best <= precision) {
                                continue;
                            }
                            package_precision[dependent] = Some(precision);
                            pending.push((dependent, precision));
                        }
                        DependencyNodeKind::External => {}
                    }
                }
            }
            for (&node, &via_precision) in &reached {
                visited_files[node] = true;
                total_visited += 1;
                if entries.len() < max_nodes {
                    let dependent = &self.nodes[node];
                    entries.push(BlastRadiusEntry {
                        key: dependent.key.clone(),
                        node_kind: dependent.kind,
                        depth,
                        via_precision,
                    });
                }
            }
            frontier = reached.into_iter().collect();
        }
        BlastRadius {
            truncated: total_visited > entries.len(),
            entries,
            total_visited,
            max_depth,
        }
    }
}
