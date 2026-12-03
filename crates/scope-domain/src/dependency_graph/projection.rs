use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeKind};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCheckStatus, DependencyEdgeKind, dependency_scope_path,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DivergentResolution {
    pub view_id: ViewId,
    pub source_path: String,
    pub full_target: Option<String>,
    pub projected_target: Option<String>,
    pub edge_kind: DependencyEdgeKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewProjectionSummary {
    pub view_id: ViewId,
    pub view_name: String,
    pub status: DependencyCheckStatus,
    pub view_manifest_hash: Option<String>,
    pub node_count: usize,
    pub edge_count: usize,
    pub gap_count: usize,
    pub comparison_available: bool,
    pub divergent_resolutions: Vec<DivergentResolution>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlobExtractionEntry {
    pub blob_oid: String,
    pub extractor_version: String,
    pub payload: serde_json::Value,
}

type ConfirmedEdge<'a> = (&'a str, &'a str, DependencyEdgeKind);

#[derive(Default)]
struct SourceDivergence<'a> {
    lost_targets: Vec<&'a str>,
    extra_targets: Vec<&'a str>,
}

pub fn compare_matching_view_projection(
    full_graph: Option<&DependencyGraph>,
    view_graph: Option<&DependencyGraph>,
    config: &RepoConfig,
    view_id: &ViewId,
) -> Result<Option<Vec<DivergentResolution>>, DependencyAnalysisError> {
    match (full_graph, view_graph) {
        (Some(full), Some(view)) if full.commit_oid == view.commit_oid => {
            compare_view_projection(full, view, config, view_id).map(Some)
        }
        _ => Ok(None),
    }
}

pub fn compare_view_projection(
    full_graph: &DependencyGraph,
    view_graph: &DependencyGraph,
    config: &RepoConfig,
    view_id: &ViewId,
) -> Result<Vec<DivergentResolution>, DependencyAnalysisError> {
    if config.views().get(view_id).is_none() {
        return Err(DependencyAnalysisError::UnknownView(view_id.clone()));
    }
    let full_edges = full_graph.confirmed_file_edges();
    let view_edges = view_graph.confirmed_file_edges();
    let mut visibility = ViewVisibility::new(config, view_id);
    let mut sources = BTreeMap::<(&str, DependencyEdgeKind), SourceDivergence<'_>>::new();
    for &(source, target, kind) in full_edges.difference(&view_edges) {
        if visibility.shows(source)? && visibility.shows(target)? {
            sources
                .entry((source, kind))
                .or_default()
                .lost_targets
                .push(target);
        }
    }
    for &(source, target, kind) in view_edges.difference(&full_edges) {
        sources
            .entry((source, kind))
            .or_default()
            .extra_targets
            .push(target);
    }
    let divergence =
        |source: &str, full: Option<&str>, projected: Option<&str>, kind| DivergentResolution {
            view_id: view_id.clone(),
            source_path: source.to_string(),
            full_target: full.map(str::to_string),
            projected_target: projected.map(str::to_string),
            edge_kind: kind,
        };
    let mut divergences = Vec::new();
    for ((source, kind), targets) in sources {
        if let ([lost], [extra]) = (
            targets.lost_targets.as_slice(),
            targets.extra_targets.as_slice(),
        ) {
            divergences.push(divergence(source, Some(lost), Some(extra), kind));
            continue;
        }
        for lost in targets.lost_targets {
            divergences.push(divergence(source, Some(lost), None, kind));
        }
        for extra in targets.extra_targets {
            divergences.push(divergence(source, None, Some(extra), kind));
        }
    }
    divergences.sort();
    Ok(divergences)
}

struct ViewVisibility<'a> {
    config: &'a RepoConfig,
    view_id: &'a ViewId,
    known: HashMap<String, bool>,
}

impl<'a> ViewVisibility<'a> {
    fn new(config: &'a RepoConfig, view_id: &'a ViewId) -> Self {
        Self {
            config,
            view_id,
            known: HashMap::new(),
        }
    }

    fn shows(&mut self, path: &str) -> Result<bool, DependencyAnalysisError> {
        if let Some(visible) = self.known.get(path) {
            return Ok(*visible);
        }
        let scope_path = dependency_scope_path(path)?;
        let label = self.config.label_for_path(&scope_path);
        let visible = self.config.views().shows(self.view_id, &scope_path, &label);
        self.known.insert(path.to_string(), visible);
        Ok(visible)
    }
}

impl DependencyGraph {
    fn confirmed_file_edges(&self) -> BTreeSet<ConfirmedEdge<'_>> {
        let mut edges = BTreeSet::new();
        for (source, node) in self.nodes.iter().enumerate() {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            for edge in self.forward_range(source) {
                let target = &self.nodes[self.forward_targets[edge] as usize];
                if self.forward_precisions[edge] == DependencyEdgePrecision::Confirmed
                    && target.kind == DependencyNodeKind::File
                {
                    edges.insert((
                        node.key.as_str(),
                        target.key.as_str(),
                        self.forward_kinds[edge],
                    ));
                }
            }
        }
        edges
    }
}
