use super::{
    DependencyGraph, DependencyGraphEdgeInput,
    crossings::findings_missing_from,
    reachability::{DependencyRoot, FileReachabilityStatus, ReachabilityProfile},
};
use crate::{
    dependency_analysis::{DependencyAnalysisError, DependencyFinding},
    repo_config::RepoConfig,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_DEPENDENCY_DIFF_EDGES: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyGraphDiff {
    pub base_commit_oid: String,
    pub head_commit_oid: String,
    pub added_edges: Vec<DependencyGraphEdgeInput>,
    pub removed_edges: Vec<DependencyGraphEdgeInput>,
    pub added_edge_count: usize,
    pub removed_edge_count: usize,
    pub new_crossings: Vec<DependencyFinding>,
    pub resolved_crossings: Vec<DependencyFinding>,
    pub newly_unreferenced_files: Vec<String>,
}

pub fn diff_dependency_graphs(
    base: &DependencyGraph,
    head: &DependencyGraph,
    config: &RepoConfig,
    base_roots: &[DependencyRoot],
    head_roots: &[DependencyRoot],
) -> Result<DependencyGraphDiff, DependencyAnalysisError> {
    let base_edges = base.edge_inputs();
    let head_edges = head.edge_inputs();
    let base_keys = base_edges.iter().map(edge_key).collect::<BTreeSet<_>>();
    let head_keys = head_edges.iter().map(edge_key).collect::<BTreeSet<_>>();
    let added = head_edges
        .iter()
        .filter(|edge| !base_keys.contains(&edge_key(edge)))
        .collect::<Vec<_>>();
    let removed = base_edges
        .iter()
        .filter(|edge| !head_keys.contains(&edge_key(edge)))
        .collect::<Vec<_>>();
    let base_crossings = base.crossing_findings(config)?;
    let head_crossings = head.crossing_findings(config)?;
    let head_has_repo_gap = head.gaps.iter().any(|gap| gap.path == ".");
    let head_gapped_paths = head
        .gaps
        .iter()
        .map(|gap| gap.path.as_str())
        .collect::<BTreeSet<_>>();
    let resolved_crossings = findings_missing_from(&base_crossings, &head_crossings)
        .into_iter()
        .filter(|finding| {
            !head_has_repo_gap && !head_gapped_paths.contains(finding.source_path.as_str())
        })
        .collect();
    let base_reachability = base.compute_reachability(base_roots, ReachabilityProfile::All);
    let head_reachability = head.compute_reachability(head_roots, ReachabilityProfile::All);
    let newly_unreferenced_files = head_reachability
        .entries
        .iter()
        .filter(|entry| {
            entry.status == FileReachabilityStatus::NoKnownReferences
                && base_reachability
                    .entry(&entry.path)
                    .is_some_and(|before| before.status == FileReachabilityStatus::Reachable)
        })
        .map(|entry| entry.path.clone())
        .collect();
    Ok(DependencyGraphDiff {
        base_commit_oid: base.commit_oid.clone(),
        head_commit_oid: head.commit_oid.clone(),
        added_edge_count: added.len(),
        removed_edge_count: removed.len(),
        added_edges: capped(added),
        removed_edges: capped(removed),
        new_crossings: findings_missing_from(&head_crossings, &base_crossings),
        resolved_crossings,
        newly_unreferenced_files,
    })
}

impl DependencyGraph {
    pub fn edge_inputs(&self) -> Vec<DependencyGraphEdgeInput> {
        let mut edges = Vec::with_capacity(self.forward_targets.len());
        for (source, node) in self.nodes.iter().enumerate() {
            for edge in self.forward_range(source) {
                let target = &self.nodes[self.forward_targets[edge] as usize];
                edges.push(DependencyGraphEdgeInput {
                    source_kind: node.kind,
                    source_key: node.key.clone(),
                    target_kind: target.kind,
                    target_key: target.key.clone(),
                    kind: self.forward_kinds[edge],
                    precision: self.forward_precisions[edge],
                });
            }
        }
        edges
    }
}

fn edge_key(edge: &DependencyGraphEdgeInput) -> impl Ord + '_ {
    (
        edge.source_kind,
        edge.source_key.as_str(),
        edge.target_kind,
        edge.target_key.as_str(),
        edge.kind,
        edge.precision,
    )
}

fn capped(edges: Vec<&DependencyGraphEdgeInput>) -> Vec<DependencyGraphEdgeInput> {
    edges
        .into_iter()
        .take(MAX_DEPENDENCY_DIFF_EDGES)
        .cloned()
        .collect()
}
