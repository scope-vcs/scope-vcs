use crate::model::{EdgePrecision, GraphNode, Language, NodeKind, PolyglotOutput};
use scope_domain::{
    dependency_analysis::{DependencyGap, ExtractorVersions, analyzer_language},
    dependency_graph::{
        DependencyEdgePrecision, DependencyGraph, DependencyGraphEdgeInput,
        DependencyGraphNodeInput, DependencyNodeCoverage,
    },
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const REPOSITORY_GAP_PATH: &str = ".";

pub(crate) fn extractor_versions(languages: &[Language]) -> ExtractorVersions {
    ExtractorVersions::from(
        languages
            .iter()
            .map(|language| {
                (
                    language.extractor().to_owned(),
                    language.extractor_version().to_owned(),
                )
            })
            .collect::<BTreeMap<_, _>>(),
    )
}

impl PolyglotOutput {
    pub fn to_dependency_graph(&self, commit_oid: &str) -> DependencyGraph {
        let analyzed = self
            .analyzed_files
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let kinds = self
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node.kind))
            .collect::<HashMap<_, _>>();
        let nodes = self
            .nodes
            .iter()
            .map(|node| node_input(node, &analyzed))
            .chain(
                self.analyzed_files
                    .iter()
                    .chain(&self.unsupported_files)
                    .map(|path| file_input(path, &analyzed)),
            )
            .collect();
        let edges = self
            .edges
            .iter()
            .filter_map(|edge| {
                Some(DependencyGraphEdgeInput {
                    source_kind: *kinds.get(edge.source.as_str())?,
                    source_key: edge.source.clone(),
                    target_kind: *kinds.get(edge.target.as_str())?,
                    target_key: edge.target.clone(),
                    kind: edge.kind,
                    precision: precision(edge.precision),
                })
            })
            .collect();
        let gaps = self
            .gaps
            .iter()
            .map(|gap| DependencyGap {
                path: if gap.path.is_empty() {
                    REPOSITORY_GAP_PATH.to_owned()
                } else {
                    gap.path.clone()
                },
                reason: gap.reason.clone(),
            })
            .collect();
        DependencyGraph {
            roots: self.roots.clone(),
            ..DependencyGraph::from_parts(
                commit_oid,
                extractor_versions(&self.languages),
                nodes,
                edges,
                gaps,
            )
        }
    }
}

fn node_input(node: &GraphNode, analyzed: &BTreeSet<&str>) -> DependencyGraphNodeInput {
    let coverage = match node.kind {
        NodeKind::File => return file_input(&node.id, analyzed),
        NodeKind::Package => DependencyNodeCoverage::Package,
        NodeKind::External => DependencyNodeCoverage::External,
    };
    DependencyGraphNodeInput {
        kind: node.kind,
        key: node.id.clone(),
        language: node
            .language
            .map(|language| language.extractor().to_owned()),
        coverage,
    }
}

fn file_input(path: &str, analyzed: &BTreeSet<&str>) -> DependencyGraphNodeInput {
    let is_analyzed = analyzed.contains(path);
    DependencyGraphNodeInput {
        kind: NodeKind::File,
        key: path.to_owned(),
        language: is_analyzed
            .then(|| analyzer_language(path).map(str::to_owned))
            .flatten(),
        coverage: if is_analyzed {
            DependencyNodeCoverage::Analyzed
        } else {
            DependencyNodeCoverage::Unsupported
        },
    }
}

fn precision(precision: EdgePrecision) -> DependencyEdgePrecision {
    match precision {
        EdgePrecision::Confirmed => DependencyEdgePrecision::Confirmed,
        EdgePrecision::Heuristic => DependencyEdgePrecision::Heuristic,
    }
}
