use super::{
    DependencyGraph, DependencyGraphEdgeInput,
    crossings::{CrossingRule, MAX_DEPENDENCY_FINDINGS, intern, ordered_findings},
    pairs::{FilePairs, Presence, present_in, via_package_in},
    reachability::{DependencyRoot, FileReachabilityStatus, ReachabilityProfile},
};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding, LabeledPath,
    },
    repo_config::RepoConfig,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_DEPENDENCY_DIFF_EDGES: usize = 500;
const BASE_ONLY: Presence = 0b01;
const HEAD_ONLY: Presence = 0b10;

enum CrossingDiff {
    New(DependencyCrossingSeverity),
    Resolved(DependencyCrossingSeverity),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyGraphDiff {
    pub base_commit_oid: String,
    pub head_commit_oid: String,
    pub added_edges: Vec<DependencyGraphEdgeInput>,
    pub removed_edges: Vec<DependencyGraphEdgeInput>,
    pub added_edge_count: usize,
    pub removed_edge_count: usize,
    pub new_crossing_count: usize,
    pub resolved_crossing_count: usize,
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
    let crossing = CrossingRule::new(config.views());
    let head_has_repo_gap = head.gaps.iter().any(|gap| gap.path == ".");
    let head_gapped_paths = head
        .gaps
        .iter()
        .map(|gap| gap.path.as_str())
        .collect::<BTreeSet<_>>();
    let mut labels = Vec::<(LabeledPath, bool)>::new();
    let pairs = FilePairs::new(&[base, head], |path| {
        Ok::<_, DependencyAnalysisError>(intern(
            &mut labels,
            (
                LabeledPath::new(config, path)?,
                head_has_repo_gap || head_gapped_paths.contains(path),
            ),
        ))
    })?;
    let change = |source: usize, target: usize, presence: Presence| {
        let severity = crossing.severity(&labels[source].0, &labels[target].0)?;
        let lost_package_coverage = via_package_in(presence) & BASE_ONLY != 0 && labels[target].1;
        match present_in(presence) {
            HEAD_ONLY => Some(CrossingDiff::New(severity)),
            BASE_ONLY if !labels[source].1 && !lost_package_coverage => {
                Some(CrossingDiff::Resolved(severity))
            }
            _ => None,
        }
    };
    let mut new_crossing_count = 0;
    let mut resolved_crossing_count = 0;
    pairs.for_each_source(|source, targets| {
        for target in targets {
            match change(pairs.class(source), target.class, target.presence) {
                Some(CrossingDiff::New(_)) => new_crossing_count += target.count,
                Some(CrossingDiff::Resolved(_)) => resolved_crossing_count += target.count,
                None => {}
            }
        }
    });
    let finding = |source: usize, target: usize| {
        crossing.finding(
            &pairs,
            (source, &labels[pairs.class(source)].0),
            (target, &labels[pairs.class(target)].0),
        )
    };
    let new_crossings = ordered_findings(
        &pairs,
        |source, target, presence| match change(source, target, presence)? {
            CrossingDiff::New(severity) => Some(severity),
            CrossingDiff::Resolved(_) => None,
        },
        MAX_DEPENDENCY_FINDINGS,
        finding,
    );
    let resolved_crossings = ordered_findings(
        &pairs,
        |source, target, presence| match change(source, target, presence)? {
            CrossingDiff::Resolved(severity) => Some(severity),
            CrossingDiff::New(_) => None,
        },
        MAX_DEPENDENCY_FINDINGS,
        finding,
    );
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
        new_crossing_count,
        resolved_crossing_count,
        new_crossings,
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
