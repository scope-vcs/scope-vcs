use crate::dependency_analysis::{
    DependencyEdgeKind, DependencyGap, ExtractorVersions, StoredDependencyAnalysis,
    analyzer_language,
};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use thiserror::Error;

mod closure;
mod crossings;
mod diff;
#[cfg(test)]
mod exposure_tests;
mod pairs;
mod projection;
mod query;
mod reachability;
mod roots;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_insights;
#[cfg(test)]
mod tests_pairs;
#[cfg(test)]
mod tests_projection;
#[cfg(test)]
mod tests_projection_jobs;
mod what_if;

pub use closure::{ViewClosureCell, ViewClosureColumn, ViewClosureMatrix, ViewSafeFlow};
pub use crossings::{DependencyCrossings, MAX_DEPENDENCY_FINDINGS};
pub use diff::{DependencyGraphDiff, MAX_DEPENDENCY_DIFF_EDGES, diff_dependency_graphs};
pub use projection::{
    BlobExtractionEntry, DivergentResolution, ExposedViewProjection, MAX_DEPENDENCY_ERROR_CHARS,
    ResolvedViewProjectionStatus, RetainedViewGraph, ValidatedViewProjectionWrite,
    ViewProjectionError, ViewProjectionGraphIdentity, ViewProjectionJob, ViewProjectionJobState,
    ViewProjectionOutcome, ViewProjectionSummary, ViewProjectionTarget, bounded_dependency_error,
    compare_matching_view_projection, compare_view_projection, resolve_exposed_view_projection,
    resolve_loaded_view_projection_status, resolve_view_projection_status, view_projection_target,
};
pub use query::{BlastRadius, BlastRadiusEntry, DependencyNeighbor, FileDependencyMap};
pub use reachability::{
    DependencyRoot, DependencyRootKind, FileReachabilityEntry, FileReachabilityStatus,
    MAX_WITNESS_NODES, ReachabilityProfile, RepositoryReachability, is_generated_or_vendored_path,
};
pub use roots::{
    configured_roots, convention_roots, discover_roots_from_paths, is_workflow_root_file,
    sorted_roots,
};
pub use what_if::{VisibilityMove, VisibilityWhatIfResult};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyNodeKind {
    File,
    Package,
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyEdgePrecision {
    Confirmed,
    Heuristic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyNodeCoverage {
    Analyzed,
    Unsupported,
    Package,
    External,
}

impl DependencyNodeCoverage {
    fn implied_by(kind: DependencyNodeKind) -> Self {
        match kind {
            DependencyNodeKind::File => Self::Unsupported,
            DependencyNodeKind::Package => Self::Package,
            DependencyNodeKind::External => Self::External,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyNode {
    pub id: u32,
    pub kind: DependencyNodeKind,
    pub key: String,
    pub language: Option<String>,
    pub coverage: DependencyNodeCoverage,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyGraphNodeInput {
    pub kind: DependencyNodeKind,
    pub key: String,
    pub language: Option<String>,
    pub coverage: DependencyNodeCoverage,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyGraphEdgeInput {
    pub source_kind: DependencyNodeKind,
    pub source_key: String,
    pub target_kind: DependencyNodeKind,
    pub target_key: String,
    pub kind: DependencyEdgeKind,
    pub precision: DependencyEdgePrecision,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum DependencyGraphError {
    #[error("dependency graph could not be encoded: {0}")]
    Encode(String),
    #[error("dependency graph could not be decoded: {0}")]
    Decode(String),
    #[error("dependency graph nodes must be sorted by kind and key with dense ids")]
    NodeOrder,
    #[error("dependency graph {0} offsets are malformed")]
    Offsets(&'static str),
    #[error("dependency graph {0} edge columns have mismatched lengths")]
    ColumnLengths(&'static str),
    #[error("dependency graph {0} edge points outside the node table")]
    TargetOutOfBounds(&'static str),
    #[error("dependency graph forward and reverse edge counts differ")]
    EdgeCountMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyGraph {
    pub commit_oid: String,
    pub extractor_versions: ExtractorVersions,
    pub nodes: Vec<DependencyNode>,
    pub forward_offsets: Vec<u32>,
    pub forward_targets: Vec<u32>,
    pub forward_kinds: Vec<DependencyEdgeKind>,
    pub forward_precisions: Vec<DependencyEdgePrecision>,
    pub reverse_offsets: Vec<u32>,
    pub reverse_targets: Vec<u32>,
    pub reverse_kinds: Vec<DependencyEdgeKind>,
    pub reverse_precisions: Vec<DependencyEdgePrecision>,
    pub gaps: Vec<DependencyGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<DependencyRoot>,
}

#[derive(Clone, Copy)]
struct IndexedEdge {
    source: u32,
    target: u32,
    kind: DependencyEdgeKind,
    precision: DependencyEdgePrecision,
}

struct Csr {
    offsets: Vec<u32>,
    targets: Vec<u32>,
    kinds: Vec<DependencyEdgeKind>,
    precisions: Vec<DependencyEdgePrecision>,
}

impl Csr {
    fn build(
        node_count: usize,
        edges: &[IndexedEdge],
        origin: impl Fn(&IndexedEdge) -> u32,
    ) -> Self {
        let mut offsets = vec![0_u32; node_count + 1];
        for edge in edges {
            offsets[origin(edge) as usize + 1] += 1;
        }
        for index in 1..offsets.len() {
            offsets[index] += offsets[index - 1];
        }
        Self {
            offsets,
            targets: edges.iter().map(|edge| edge.target).collect(),
            kinds: edges.iter().map(|edge| edge.kind).collect(),
            precisions: edges.iter().map(|edge| edge.precision).collect(),
        }
    }
}

impl DependencyGraph {
    pub fn from_parts(
        commit_oid: impl Into<String>,
        extractor_versions: ExtractorVersions,
        nodes: Vec<DependencyGraphNodeInput>,
        edges: Vec<DependencyGraphEdgeInput>,
        gaps: Vec<DependencyGap>,
    ) -> Self {
        let nodes = merged_nodes(nodes, &edges);
        let index_of = |kind: DependencyNodeKind, key: &str| {
            nodes
                .binary_search_by(|node| (node.kind, node.key.as_str()).cmp(&(kind, key)))
                .ok()
                .map(|index| index as u32)
        };
        let mut indexed = edges
            .iter()
            .filter_map(|edge| {
                Some(IndexedEdge {
                    source: index_of(edge.source_kind, &edge.source_key)?,
                    target: index_of(edge.target_kind, &edge.target_key)?,
                    kind: edge.kind,
                    precision: edge.precision,
                })
            })
            .collect::<Vec<_>>();
        indexed.sort_by_key(|edge| (edge.source, edge.target, edge.kind, edge.precision));
        indexed.dedup_by_key(|edge| (edge.source, edge.target, edge.kind));
        let forward = Csr::build(nodes.len(), &indexed, |edge| edge.source);
        let mut reversed = indexed
            .iter()
            .map(|edge| IndexedEdge {
                source: edge.target,
                target: edge.source,
                kind: edge.kind,
                precision: edge.precision,
            })
            .collect::<Vec<_>>();
        reversed.sort_by_key(|edge| (edge.source, edge.target, edge.kind));
        let reverse = Csr::build(nodes.len(), &reversed, |edge| edge.source);
        let mut gaps = gaps;
        gaps.sort();
        gaps.dedup();
        Self {
            commit_oid: commit_oid.into(),
            extractor_versions,
            nodes,
            forward_offsets: forward.offsets,
            forward_targets: forward.targets,
            forward_kinds: forward.kinds,
            forward_precisions: forward.precisions,
            reverse_offsets: reverse.offsets,
            reverse_targets: reverse.targets,
            reverse_kinds: reverse.kinds,
            reverse_precisions: reverse.precisions,
            gaps,
            roots: Vec::new(),
        }
    }

    pub fn from_analysis(analysis: &StoredDependencyAnalysis) -> Self {
        let file = |path: &str, coverage| DependencyGraphNodeInput {
            kind: DependencyNodeKind::File,
            key: path.to_string(),
            language: match coverage {
                DependencyNodeCoverage::Analyzed => analyzer_language(path).map(str::to_string),
                DependencyNodeCoverage::Unsupported
                | DependencyNodeCoverage::Package
                | DependencyNodeCoverage::External => None,
            },
            coverage,
        };
        let nodes = analysis
            .analyzed_files
            .iter()
            .map(|path| file(path, DependencyNodeCoverage::Analyzed))
            .chain(
                analysis
                    .unsupported_files
                    .iter()
                    .map(|path| file(path, DependencyNodeCoverage::Unsupported)),
            )
            .collect();
        let edges = analysis
            .edges
            .iter()
            .map(|edge| DependencyGraphEdgeInput {
                source_kind: DependencyNodeKind::File,
                source_key: edge.source_path.clone(),
                target_kind: DependencyNodeKind::File,
                target_key: edge.target_path.clone(),
                kind: edge.kind,
                precision: DependencyEdgePrecision::Confirmed,
            })
            .collect();
        Self {
            roots: analysis.discovered_roots.clone(),
            ..Self::from_parts(
                analysis.commit_oid.as_str(),
                ExtractorVersions::js_ts_default(),
                nodes,
                edges,
                analysis.gaps.clone(),
            )
        }
    }

    pub fn validate(&self) -> Result<(), DependencyGraphError> {
        for (index, node) in self.nodes.iter().enumerate() {
            if node.id as usize != index {
                return Err(DependencyGraphError::NodeOrder);
            }
        }
        if self
            .nodes
            .windows(2)
            .any(|pair| (pair[0].kind, &pair[0].key) >= (pair[1].kind, &pair[1].key))
        {
            return Err(DependencyGraphError::NodeOrder);
        }
        let node_count = self.nodes.len();
        validate_csr(
            "forward",
            node_count,
            &self.forward_offsets,
            &self.forward_targets,
            self.forward_kinds.len(),
            self.forward_precisions.len(),
        )?;
        validate_csr(
            "reverse",
            node_count,
            &self.reverse_offsets,
            &self.reverse_targets,
            self.reverse_kinds.len(),
            self.reverse_precisions.len(),
        )?;
        if self.forward_targets.len() != self.reverse_targets.len() {
            return Err(DependencyGraphError::EdgeCountMismatch);
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, DependencyGraphError> {
        serde_json::to_vec(self).map_err(|error| DependencyGraphError::Encode(error.to_string()))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, DependencyGraphError> {
        let graph = serde_json::from_slice::<Self>(bytes)
            .map_err(|error| DependencyGraphError::Decode(error.to_string()))?;
        graph.validate()?;
        Ok(graph)
    }

    pub fn at_commit(self, commit_oid: &str) -> Self {
        Self {
            commit_oid: commit_oid.to_string(),
            ..self
        }
    }

    pub fn analyzed_files(&self) -> impl Iterator<Item = &str> {
        self.nodes
            .iter()
            .filter(|node| {
                node.kind == DependencyNodeKind::File
                    && node.coverage == DependencyNodeCoverage::Analyzed
            })
            .map(|node| node.key.as_str())
    }

    pub fn is_unsupported(&self) -> bool {
        let mut has_analyzed = false;
        let mut has_unsupported = false;
        for node in &self.nodes {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            match node.coverage {
                DependencyNodeCoverage::Analyzed => has_analyzed = true,
                DependencyNodeCoverage::Unsupported => has_unsupported = true,
                DependencyNodeCoverage::Package | DependencyNodeCoverage::External => {}
            }
        }
        !has_analyzed && has_unsupported && self.forward_targets.is_empty() && self.gaps.is_empty()
    }

    pub fn node_index(&self, kind: DependencyNodeKind, key: &str) -> Option<usize> {
        self.nodes
            .binary_search_by(|node| (node.kind, node.key.as_str()).cmp(&(kind, key)))
            .ok()
    }

    fn forward_range(&self, node: usize) -> Range<usize> {
        self.forward_offsets[node] as usize..self.forward_offsets[node + 1] as usize
    }

    fn reverse_range(&self, node: usize) -> Range<usize> {
        self.reverse_offsets[node] as usize..self.reverse_offsets[node + 1] as usize
    }
}

fn merged_nodes(
    nodes: Vec<DependencyGraphNodeInput>,
    edges: &[DependencyGraphEdgeInput],
) -> Vec<DependencyNode> {
    let implied = edges.iter().flat_map(|edge| {
        [
            (edge.source_kind, edge.source_key.as_str()),
            (edge.target_kind, edge.target_key.as_str()),
        ]
        .map(|(kind, key)| DependencyGraphNodeInput {
            kind,
            key: key.to_string(),
            language: None,
            coverage: DependencyNodeCoverage::implied_by(kind),
        })
    });
    let mut inputs = nodes.into_iter().chain(implied).collect::<Vec<_>>();
    inputs.sort_by(|left, right| {
        (left.kind, &left.key, left.coverage).cmp(&(right.kind, &right.key, right.coverage))
    });
    let mut merged = Vec::<DependencyNode>::with_capacity(inputs.len());
    for input in inputs {
        match merged.last_mut() {
            Some(last) if last.kind == input.kind && last.key == input.key => {
                if last.language.is_none() {
                    last.language = input.language;
                }
            }
            Some(_) | None => merged.push(DependencyNode {
                id: merged.len() as u32,
                kind: input.kind,
                key: input.key,
                language: input.language,
                coverage: input.coverage,
            }),
        }
    }
    merged
}

fn validate_csr(
    direction: &'static str,
    node_count: usize,
    offsets: &[u32],
    targets: &[u32],
    kinds: usize,
    precisions: usize,
) -> Result<(), DependencyGraphError> {
    if targets.len() != kinds || targets.len() != precisions {
        return Err(DependencyGraphError::ColumnLengths(direction));
    }
    if offsets.len() != node_count + 1
        || offsets.first() != Some(&0)
        || offsets.last().map(|last| *last as usize) != Some(targets.len())
        || offsets.windows(2).any(|pair| pair[0] > pair[1])
    {
        return Err(DependencyGraphError::Offsets(direction));
    }
    if targets.iter().any(|target| *target as usize >= node_count) {
        return Err(DependencyGraphError::TargetOutOfBounds(direction));
    }
    Ok(())
}
